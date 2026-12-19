//! Everything a command reads from its surroundings, read once: the
//! environment, the working directory, the time, the host name and the
//! parent process.
//!
//! A command takes a [`Ctx`] instead of calling `std::env::var`, so a test
//! supplies the surroundings with [`Ctx::from_pairs`] and every decision is
//! made from one snapshot. An empty variable counts as unset everywhere.
//! [`VARS`] lists every `FOREMAIN_*` name the crates use; in a debug build,
//! reading a `FOREMAIN_*` name that is not in it panics.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::paths::{Base, PathError, Paths};

/// A snapshot of environment variables. An empty value counts as unset.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Vars(BTreeMap<String, String>);

impl Vars {
    /// This process's environment. Variables that are not valid UTF-8 are
    /// left out.
    pub fn from_process() -> Vars {
        Vars(
            std::env::vars_os()
                .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
                .collect(),
        )
    }

    /// Variables from pairs, for tests and for callers that build them.
    pub fn from_pairs<I, K, V>(pairs: I) -> Vars
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        Vars(
            pairs
                .into_iter()
                .map(|(k, v)| (k.into(), v.into()))
                .collect(),
        )
    }

    /// Set one variable; an empty value counts as unset.
    pub fn set(&mut self, key: &str, val: &str) {
        self.0.insert(key.into(), val.into());
    }

    /// A variable's value; `None` when unset or empty.
    pub fn get(&self, key: &str) -> Option<&str> {
        listed(key);
        self.0
            .get(key)
            .map(String::as_str)
            .filter(|v| !v.is_empty())
    }

    /// A variable's value as stored, empty included; `None` only when unset.
    pub fn raw(&self, key: &str) -> Option<&str> {
        listed(key);
        self.0.get(key).map(String::as_str)
    }

    /// The first of `keys` that is set.
    pub fn first(&self, keys: &[&str]) -> Option<&str> {
        keys.iter().find_map(|k| self.get(k))
    }

    /// An integer setting; `def` when unset or not a number.
    pub fn int(&self, keys: &[&str], def: i64) -> i64 {
        self.first(keys)
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(def)
    }

    /// Every variable, in name order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }

    /// The XDG base directories these variables name.
    pub fn paths(&self) -> Paths {
        Paths::from_lookup(|k| self.get(k).map(str::to_owned))
    }
}

/// The surroundings of one command run.
#[derive(Debug, Clone)]
pub struct Ctx {
    /// Environment variables.
    pub vars: Vars,
    /// Working directory.
    pub cwd: PathBuf,
    /// Now, seconds since the Unix epoch.
    pub now: i64,
    /// This computer's host name.
    pub host: String,
    /// Parent process ID.
    pub ppid: u32,
}

impl Ctx {
    /// This process's surroundings.
    pub fn from_process() -> Ctx {
        Ctx {
            vars: Vars::from_process(),
            cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            now: crate::clock::unix_secs(),
            host: gethostname::gethostname().to_string_lossy().into_owned(),
            ppid: std::os::unix::process::parent_id(),
        }
    }

    /// Fixed surroundings for a test: these variables, working directory
    /// `/`, time zero, host `host`, parent process 1.
    pub fn from_pairs<I, K, V>(pairs: I) -> Ctx
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        Ctx {
            vars: Vars::from_pairs(pairs),
            cwd: PathBuf::from("/"),
            now: 0,
            host: "host".into(),
            ppid: 1,
        }
    }

    /// A variable's value; `None` when unset or empty.
    pub fn var(&self, key: &str) -> Option<&str> {
        self.vars.get(key)
    }

    /// The XDG base directories.
    pub fn paths(&self) -> Paths {
        self.vars.paths()
    }

    /// `HOME`, when it is an absolute path.
    pub fn home(&self) -> Option<PathBuf> {
        self.paths().home().map(Path::to_path_buf)
    }

    /// One XDG base directory.
    pub fn base(&self, base: Base) -> Result<PathBuf, PathError> {
        self.paths().base(base).map(Path::to_path_buf)
    }
}

/// In a debug build, panics when `key` is a `FOREMAIN_*` name that is not
/// in [`VARS`]. Every read by name goes through [`Vars::get`] or
/// [`Vars::raw`], which call this.
fn listed(key: &str) {
    debug_assert!(
        !key.starts_with("FOREMAIN_") || VARS.binary_search_by(|(n, ..)| n.cmp(&key)).is_ok(),
        "{key} is not in ctx::VARS: add it there, with how it is used and one line of help"
    );
}

/// How foremAIn uses a variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Use {
    /// Read from the environment.
    Read,
    /// Set for a child process foremAIn starts.
    Set,
    /// Read and also set for a child process.
    ReadSet,
    /// Written as a prefix in an agent's shell command (`NAME=value cmd`),
    /// read from the command text, not the environment.
    Command,
    /// A constant naming a variable whose name a user may change.
    Default,
}

/// Every `FOREMAIN_*` variable name the crates use, with how and what for.
/// A test keeps this list and the source in step.
pub const VARS: &[(&str, Use, &str)] = &[
    (
        "FOREMAIN_ACCOUNTS",
        Use::Read,
        "extra Claude Code account directories for `sessions`",
    ),
    (
        "FOREMAIN_AGENT_NAME",
        Use::Read,
        "the agent part of a bus identity",
    ),
    (
        "FOREMAIN_AGENT_REFS",
        Use::Read,
        "agent refs mode for the git hooks and the hook",
    ),
    (
        "FOREMAIN_ALLOW",
        Use::Command,
        "a reason prefix that lets a guarded command through",
    ),
    ("FOREMAIN_BUS", Use::Read, "the bus a session posts to"),
    (
        "FOREMAIN_BUS_CATCHUP_HOURS",
        Use::Read,
        "how far back bus catch-up reads",
    ),
    (
        "FOREMAIN_BUS_CATCHUP_TRUNC",
        Use::Read,
        "length a catch-up message is cut to",
    ),
    (
        "FOREMAIN_BUS_INFO_CAP",
        Use::Read,
        "most info messages delivered at once",
    ),
    (
        "FOREMAIN_BUS_MAX_BYTES",
        Use::Read,
        "most bytes of bus messages delivered at once",
    ),
    (
        "FOREMAIN_BUS_MCP_SHARED",
        Use::Read,
        "the shared bus, as the MCP server names it",
    ),
    (
        "FOREMAIN_BUS_PARTY",
        Use::ReadSet,
        "which party of a shared bus this computer is",
    ),
    ("FOREMAIN_BUS_SHARED", Use::Read, "the shared bus directory"),
    (
        "FOREMAIN_BUS_URGENT_CAP",
        Use::Read,
        "most urgent messages delivered at once",
    ),
    (
        "FOREMAIN_BUS_WARN_CAP",
        Use::Read,
        "most warnings delivered at catch-up",
    ),
    (
        "FOREMAIN_CHOPSBUSTER",
        Use::Read,
        "turns the chopsbuster lab check off",
    ),
    (
        "FOREMAIN_CLICKHOUSE_URL",
        Use::Read,
        "where `otel report` reads spans",
    ),
    (
        "FOREMAIN_COLDSTART",
        Use::Read,
        "turns the cold-start marker off",
    ),
    (
        "FOREMAIN_COLOR",
        Use::Read,
        "colour in `bus status` without a terminal",
    ),
    (
        "FOREMAIN_CONTAINER_VM_GUARD",
        Use::Read,
        "turns the container VM guard on or off",
    ),
    (
        "FOREMAIN_CONTAINER_VM_OK",
        Use::Read,
        "lets one command past the container VM guard",
    ),
    (
        "FOREMAIN_CONTAINER_VM_SENTINELS",
        Use::Read,
        "files that mark a container VM",
    ),
    (
        "FOREMAIN_DAG_GH_TOKEN",
        Use::Default,
        "token variable `dag` uses for GitHub",
    ),
    (
        "FOREMAIN_DRIVEN_BY",
        Use::Set,
        "the principal `drive` runs a harness for",
    ),
    (
        "FOREMAIN_FORGE",
        Use::Read,
        "the forge kind, overriding detection",
    ),
    (
        "FOREMAIN_FORGE_TOKEN",
        Use::Default,
        "token variable for Forgejo and Gitea",
    ),
    (
        "FOREMAIN_GIT_HOOKS",
        Use::Read,
        "turns foremAIn's own git hooks off",
    ),
    (
        "FOREMAIN_GIT_HOOK_DISPATCHED",
        Use::ReadSet,
        "marks a git hook already dispatched",
    ),
    (
        "FOREMAIN_HANDOFF_STOP_THROTTLE_MIN",
        Use::Read,
        "minutes between handoff nudges at stop",
    ),
    (
        "FOREMAIN_HARNESS",
        Use::ReadSet,
        "the harness a session runs in",
    ),
    (
        "FOREMAIN_HOOK_BUDGET_MS",
        Use::Read,
        "time budget of one hook run",
    ),
    ("FOREMAIN_INCHWORM", Use::Read, "the inchworm gate mode"),
    (
        "FOREMAIN_INCHWORM_LEDGER",
        Use::Read,
        "the inchworm ledger file",
    ),
    (
        "FOREMAIN_INCHWORM_RECORDS",
        Use::Read,
        "the inchworm records directory",
    ),
    (
        "FOREMAIN_INCHWORM_STABLE",
        Use::Read,
        "the inchworm stable-runs file",
    ),
    (
        "FOREMAIN_ISSUE_CHECK",
        Use::Read,
        "turns the issue check off",
    ),
    (
        "FOREMAIN_JOBS_DIR",
        Use::Read,
        "where `wait` looks for job files",
    ),
    (
        "FOREMAIN_NET_TIMEOUT",
        Use::Read,
        "network call timeout in seconds",
    ),
    (
        "FOREMAIN_OWNER",
        Use::Read,
        "the owner part of a bus identity",
    ),
    (
        "FOREMAIN_PRE_PUSH_CHECK",
        Use::Read,
        "turns the pre-push check off",
    ),
    (
        "FOREMAIN_PRE_PUSH_LEASE",
        Use::Read,
        "turns the pre-push fleet lease check off",
    ),
    (
        "FOREMAIN_PRE_PUSH_SCAN",
        Use::Read,
        "turns the pre-push scan off",
    ),
    (
        "FOREMAIN_REAP_ALLOW_IGNORED",
        Use::Read,
        "lets `reap` remove a worktree with ignored files",
    ),
    (
        "FOREMAIN_REASON",
        Use::Command,
        "a reason prefix recorded with a guarded command",
    ),
    (
        "FOREMAIN_REVIEW_SINCE",
        Use::Set,
        "the start of the window `review` collects",
    ),
    ("FOREMAIN_RUN_CHECK", Use::Read, "turns the `run` check off"),
    (
        "FOREMAIN_SCRATCH",
        Use::Read,
        "the session's scratch directory",
    ),
    (
        "FOREMAIN_SCRATCH_DISK_MIN_GB",
        Use::Read,
        "free disk below which scratch warns",
    ),
    (
        "FOREMAIN_SCRATCH_REMOVE_ON_END",
        Use::Read,
        "removes scratch when a session ends",
    ),
    (
        "FOREMAIN_SCRATCH_SELF_MAX_GB",
        Use::Read,
        "scratch size above which it warns",
    ),
    (
        "FOREMAIN_SESSION",
        Use::ReadSet,
        "the session a launcher started, read by `hunt` from each process",
    ),
    ("FOREMAIN_SESSION_ID", Use::ReadSet, "the session's id"),
    (
        "FOREMAIN_SSH",
        Use::Read,
        "the ssh command the bus sync runs",
    ),
    (
        "FOREMAIN_STOP_CHECK",
        Use::Read,
        "the check run at stop, or off",
    ),
    ("FOREMAIN_TAB_TITLE", Use::Read, "turns tab titles on"),
    (
        "FOREMAIN_UPDATE_GOLDEN",
        Use::Read,
        "rewrites a golden test file instead of comparing with it",
    ),
    (
        "FOREMAIN_VECTORS_DECK",
        Use::Set,
        "the deck the vectors check renders",
    ),
    (
        "FOREMAIN_WAIT_GUARD",
        Use::Read,
        "turns the wait guard on or off",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn empty_counts_as_unset_and_first_and_int_follow() {
        let mut v = Vars::from_pairs([("A", ""), ("B", "7"), ("C", "x")]);
        assert_eq!(v.get("A"), None);
        assert_eq!(v.raw("A"), Some(""));
        assert_eq!(v.first(&["A", "B"]), Some("7"));
        assert_eq!(v.int(&["A", "B"], 1), 7);
        assert_eq!(v.int(&["C"], 1), 1);
        assert_eq!(v.int(&["Z"], 3), 3);
        v.set("A", "a");
        assert_eq!(v.get("A"), Some("a"));
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "FOREMAIN_NOT_LISTED is not in ctx::VARS")]
    fn an_unlisted_foremain_name_panics_in_debug() {
        Ctx::from_pairs([("FOREMAIN_NOT_LISTED", "1")]).var("FOREMAIN_NOT_LISTED");
    }

    #[test]
    fn listed_and_other_names_are_read() {
        let c = Ctx::from_pairs([("FOREMAIN_BUS", "b"), ("HOME", "/h")]);
        assert_eq!(c.var("FOREMAIN_BUS"), Some("b"));
        assert_eq!(c.var("HOME"), Some("/h"));
        assert_eq!(c.vars.raw("HOME"), Some("/h"));
        assert_eq!(c.vars.first(&["FOREMAIN_OWNER", "HOME"]), Some("/h"));
        assert_eq!(c.vars.int(&["FOREMAIN_NET_TIMEOUT"], 5), 5);
    }

    #[test]
    fn paths_come_from_the_snapshot() {
        let c = Ctx::from_pairs([("HOME", "/h"), ("XDG_STATE_HOME", "rel")]);
        assert_eq!(c.home(), Some(PathBuf::from("/h")));
        assert_eq!(
            c.base(Base::State).unwrap(),
            PathBuf::from("/h/.local/state")
        );
        assert_eq!(c.var("HOME"), Some("/h"));
        assert!(
            Ctx::from_pairs::<[(&str, &str); 0], &str, &str>([])
                .home()
                .is_none()
        );
    }

    #[test]
    fn from_process_reads_this_process() {
        let c = Ctx::from_process();
        assert!(c.now > 1_577_836_800);
        assert_eq!(c.cwd, std::env::current_dir().unwrap());
        assert_eq!(c.ppid, std::os::unix::process::parent_id());
        assert_eq!(
            c.var("PATH"),
            std::env::var("PATH")
                .ok()
                .filter(|p| !p.is_empty())
                .as_deref()
        );
    }

    /// Every `FOREMAIN_*` name in the crates' sources is in [`VARS`], and
    /// every name in [`VARS`] is still used.
    #[test]
    fn the_table_lists_every_foremain_variable() {
        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut found = BTreeSet::new();
        let mut stack = vec![crates];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                let name = e.file_name();
                if p.is_dir() {
                    if name != "target" && name != "tests" {
                        stack.push(p);
                    }
                } else if p.extension().is_some_and(|x| x == "rs")
                    && p.components().any(|c| c.as_os_str() == "src")
                    && !p.ends_with("foremain-sys/src/ctx.rs")
                {
                    let text = std::fs::read_to_string(&p).unwrap();
                    found.extend(names(&text));
                }
            }
        }
        let listed: BTreeSet<String> = VARS.iter().map(|(n, ..)| (*n).to_owned()).collect();
        let missing: Vec<_> = found.difference(&listed).collect();
        let stale: Vec<_> = listed.difference(&found).collect();
        assert!(missing.is_empty(), "used but not in ctx::VARS: {missing:?}");
        assert!(
            stale.is_empty(),
            "in ctx::VARS but no longer used: {stale:?}"
        );
        let sorted: Vec<_> = VARS.iter().map(|(n, ..)| *n).collect();
        let mut want = sorted.clone();
        want.sort_unstable();
        assert_eq!(sorted, want, "keep ctx::VARS in name order");
    }

    /// `"FOREMAIN_..."` string literals in `text`.
    fn names(text: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut rest = text;
        while let Some(i) = rest.find("\"FOREMAIN_") {
            let s = &rest[i + 1..];
            let end = s
                .find(|c: char| !(c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'))
                .unwrap_or(s.len());
            if s[end..].starts_with('"') {
                out.push(s[..end].to_owned());
            }
            rest = &s[end..];
        }
        out
    }
}
