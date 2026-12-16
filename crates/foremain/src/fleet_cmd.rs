//! `foremain fleet` (design 45): the fleet store, a branch of the team's
//! git remote that every machine keeps a clone of. A machine writes only
//! its own files and the files of lanes it leases, so a sync is fetch,
//! replay this machine's changes on the fetched tip, and a push without
//! force, retried when another machine pushed first (45.2).

use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::{ArgMatches, Command};
use foremain_core::fleet::FleetConfig;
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
    let config = ctx
        .user_config()
        .required()?
        .parse_section::<FleetConfig>("fleet")?
        .unwrap_or_default();
    let machine = crate::sessions::ctx::machine_name(&ctx.bus_env());
    Store::from_config(&config, &ctx.vars, &machine)?.ok_or_else(|| {
        "the fleet store is not configured\nwhy: fleet.repo names the git remote that holds it (design 45.9)\nfix: set fleet.repo in config.yaml to a remote every machine can push to".to_owned()
    })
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

/// The keeper's sync pass (design 45.2): every 60 seconds when the store
/// is configured. Returns a line for the keeper's log when it failed.
pub fn keeper_pass(ctx: &crate::sessions::ctx::Ctx) -> Option<String> {
    let config = match ctx
        .user_config()
        .or_default()
        .parse_section::<FleetConfig>("fleet")
    {
        Ok(c) => c.unwrap_or_default(),
        Err(e) => return Some(format!("fleet: {e}")),
    };
    match Store::from_config(&config, ctx.env.vars(), &ctx.machine) {
        Ok(Some(store)) => store.sync().err().map(|e| format!("fleet: {e}")),
        Ok(None) => None,
        Err(e) => Some(format!("fleet: {e}")),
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
}
