//! Phase 4 tools (design section 17): `worktree reap`, `closeout check`,
//! `next-id`, `coldstart`, `room`, `scratch`, `pr overlap`, `memory`, and the
//! `ci` gates `instructions-size` and `agent-refs`.
//!
//! Decisions live in `foremain-core`; these modules gather facts (through
//! `foremain-git` for every `git` call and `foremain-forge` for every forge
//! question) and do what was decided.

use clap::{ArgMatches, Command};

mod ci_gates;
mod closeout;
pub(crate) mod coldstart;
pub mod common;
mod memory;
mod next_id;
mod pr_overlap;
pub(crate) mod procs;
mod prose;
pub use procs::pid_alive as procs_pid_alive;
mod reap;
pub mod room;
pub(crate) mod scratch;

/// The built command for `group verb`, replacing its stub; `None` when this
/// module does not build it.
pub fn verb_command(group: &str, verb: &str) -> Option<Command> {
    Some(match (group, verb) {
        ("worktree", "reap") => reap::command(),
        ("closeout", "check") => closeout::command(),
        ("coldstart", v) => coldstart::command(v),
        ("room", v) => room::command(v),
        ("scratch", "clean") => crate::disk_care::cmd::command(),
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
    io: &mut crate::repo::Io<'_>,
) -> Option<u8> {
    Some(match (group, verb) {
        ("next-id", _) => next_id::run(gm, ctx, io),
        ("worktree", Some(("reap", m))) => reap::run(m, ctx, io),
        ("closeout", Some(("check", m))) => closeout::run(m, ctx, io),
        ("coldstart", Some((v, m))) => coldstart::run(v, m, ctx, io),
        ("room", Some((v, m))) => room::run(v, m, ctx, io),
        ("scratch", Some(("clean", m))) => crate::disk_care::cmd::run(m, ctx, io),
        ("scratch", Some((v, m))) => scratch::run(v, m, io),
        ("pr", Some(("overlap", m))) => pr_overlap::run(m, ctx, io),
        ("prose", Some(("scan", m))) => prose::run(m, io),
        ("memory", Some((v, m))) => memory::run(v, m, ctx, io),
        ("ci", Some((v @ ("instructions-size" | "agent-refs"), m))) => ci_gates::run(v, m, ctx, io),
        _ => return None,
    })
}
