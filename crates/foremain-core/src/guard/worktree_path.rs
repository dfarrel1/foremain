//! `guard.worktree-path` (design 36.4, on by default): refuse creating a git
//! worktree in a folder a restart empties (`/tmp`, `/run`, `/dev/shm`,
//! `$TMPDIR`, and `/private/tmp` and `/var/folders` on macOS). Its
//! uncommitted work, and any session working in it, would be lost at the
//! next restart. A session or repository that itself lives in such a folder
//! is not refused: it loses everything at a restart anyway.

use super::{GuardContext, GuardId, Refusal, command_allows, override_line, shown};
use crate::command::{ParsedCommand, SimpleCommand, Word};
use crate::continuity::{SAFE_WORKTREE_ROOT, reboot_cleared, worktree_add_path};

/// The folder a `git [-C dir] worktree add` creates, resolved against the
/// session's folder.
fn target(cmd: &SimpleCommand, ctx: &GuardContext) -> Option<String> {
    let (_, argv) = cmd.effective();
    let words: Vec<&str> = argv.iter().map(Word::text).collect();
    if words.first().map(|w| crate::command::basename(w)) != Some("git") {
        return None;
    }
    let mut base = ctx.cwd.clone();
    let mut i = 1;
    while i + 1 < words.len() && words[i].starts_with('-') {
        if words[i] == "-C" {
            base = ctx.resolve(&base, words[i + 1])?;
            i += 1;
        }
        i += 1;
    }
    let path = worktree_add_path(&words[i..])?;
    ctx.resolve(&base, &path)
}

pub(super) fn check(parsed: &ParsedCommand, ctx: &GuardContext) -> Option<Refusal> {
    let tmpdir = ctx.tmpdir.as_deref();
    if reboot_cleared(&ctx.cwd, ctx.os, tmpdir).is_some() {
        return None;
    }
    for cmd in &parsed.commands {
        let Some(path) = target(cmd, ctx) else {
            continue;
        };
        let Some(why) = reboot_cleared(&path, ctx.os, tmpdir) else {
            continue;
        };
        if command_allows(cmd, GuardId::WorktreePath) {
            continue;
        }
        let leaf = path
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or("wt");
        let text = format!(
            "Refused: a git worktree at {path}.\nCommand: {}\n\n\
Why: {why}, so its uncommitted work and any session working in it are\n\
lost. Restoring sessions after a restart (foremain sessions restore)\n\
cannot bring back work that was never committed.\n\n\
Instead: put it under {SAFE_WORKTREE_ROOT}/{leaf}\n\n\
{}",
            shown(cmd),
            override_line(GuardId::WorktreePath)
        );
        return Some(Refusal {
            guard: GuardId::WorktreePath,
            what: format!("git worktree add {path}"),
            text,
        });
    }
    None
}
