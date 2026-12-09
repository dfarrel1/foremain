//! Phase 4 tools (design section 17): `worktree reap`, `closeout check`,
//! `next-id`, `coldstart`, `scratch`, `pr overlap`, `memory`, and the
//! `ci` gates `instructions-size` and `agent-refs`.
//!
//! Decisions live in `foremain-core`; these modules gather facts (through
//! `foremain-git` for every `git` call and `foremain-forge` for every forge
//! question) and do what was decided.

use std::process::ExitCode;

use clap::{ArgMatches, Command};

/// Every command path this module builds, for tests that walk the stubs.
pub const BUILT: &[&[&str]] = &[
    &["worktree", "reap"],
    &["closeout", "check"],
    &["coldstart", "leave"],
    &["coldstart", "check"],
    &["coldstart", "show"],
    &["coldstart", "clear"],
    &["scratch", "sweep"],
    &["scratch", "watch"],
    &["scratch", "report"],
    &["pr", "overlap"],
    &["prose", "scan"],
    &["memory", "seed"],
    &["memory", "budget"],
    &["ci", "instructions-size"],
    &["ci", "agent-refs"],
    &["next-id"],
];

mod ci_gates;
mod closeout;
pub(crate) mod coldstart;
pub mod common;
mod memory;
mod next_id;
mod pr_overlap;
mod procs;
mod prose;
pub use procs::pid_alive as procs_pid_alive;
mod reap;
pub(crate) mod scratch;

/// The built command for `group verb`, replacing its stub; `None` when this
/// module does not build it.
pub fn verb_command(group: &str, verb: &str) -> Option<Command> {
    Some(match (group, verb) {
        ("worktree", "reap") => reap::command(),
        ("closeout", "check") => closeout::command(),
        ("coldstart", v) => coldstart::command(v),
        ("scratch", v) => scratch::command(v),
        ("pr", "overlap") => pr_overlap::command(),
        ("prose", "scan") => prose::command(),
        ("memory", v) => memory::command(v),
        ("ci", v @ ("instructions-size" | "agent-refs")) => ci_gates::command(v),
        _ => return None,
    })
}

/// The built command for a group with no verbs.
pub fn single_command(group: &str) -> Option<Command> {
    (group == "next-id").then(next_id::command)
}

/// Run a built command; `None` when this module does not build it.
pub fn dispatch(
    group: &str,
    verb: Option<(&str, &ArgMatches)>,
    gm: &ArgMatches,
    ctx: &crate::repo::Ctx,
) -> Option<ExitCode> {
    Some(match (group, verb) {
        ("next-id", _) => next_id::run(gm, ctx),
        ("worktree", Some(("reap", m))) => reap::run(m, ctx),
        ("closeout", Some(("check", m))) => closeout::run(m, ctx),
        ("coldstart", Some((v, m))) => coldstart::run(v, m),
        ("scratch", Some((v, m))) => scratch::run(v, m),
        ("pr", Some(("overlap", m))) => pr_overlap::run(m, ctx),
        ("prose", Some(("scan", m))) => prose::run(m),
        ("memory", Some((v, m))) => memory::run(v, m, ctx),
        ("ci", Some((v @ ("instructions-size" | "agent-refs"), m))) => ci_gates::run(v, m),
        _ => return None,
    })
}
