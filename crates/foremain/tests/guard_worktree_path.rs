//! `guard.worktree-path` (design 36.4): a git worktree in a folder a
//! restart empties is refused with the fix; durable folders, other commands,
//! sessions that already live there and the override pass.

use foremain_core::continuity::Os;
use foremain_core::guard::{self, Facts, GuardContext, WorktreeKind};

struct NoFs;
impl Facts for NoFs {
    fn worktree_kind(&self, _: &str) -> WorktreeKind {
        WorktreeKind::NotWorktree
    }
    fn read_text(&self, _: &str) -> Option<String> {
        None
    }
}

fn ctx(cwd: &str) -> GuardContext {
    let mut c = GuardContext::new(cwd);
    c.home = Some("/srv/u".into());
    c.os = Os::Linux;
    c
}

fn refused(cmd: &str, c: &GuardContext) -> Option<String> {
    guard::check_shell(&foremain_shell::parse(cmd), c, &NoFs)
        .filter(|r| r.guard == guard::GuardId::WorktreePath)
        .map(|r| r.text)
}

#[test]
fn a_worktree_in_a_folder_a_restart_empties_is_refused_with_the_fix() {
    let c = ctx("/src/repo");
    let r = refused("git worktree add -b track/a /tmp/wt origin/main", &c).unwrap();
    assert!(r.contains("Refused: a git worktree at /tmp/wt."), "{r}");
    assert!(
        r.contains("Instead: put it under ~/.cache/foremain/worktrees/wt"),
        "{r}"
    );
    assert!(r.contains("FOREMAIN_ALLOW=worktree-path"), "{r}");
    assert!(refused("cd /x && git -C /src/repo worktree add ../../tmp/w2", &c).is_some());
    let mut t = ctx("/src/repo");
    t.tmpdir = Some("/scratch/t".into());
    assert!(refused("git worktree add /scratch/t/w", &t).is_some());
    let mut mac = ctx("/src/repo");
    mac.os = Os::Mac;
    assert!(refused("git worktree add /private/tmp/w", &mac).is_some());
}

#[test]
fn durable_folders_other_commands_and_the_override_pass() {
    let c = ctx("/src/repo");
    assert!(refused("git worktree add ~/.cache/foremain/worktrees/a", &c).is_none());
    assert!(refused("git worktree list", &c).is_none());
    assert!(refused("git worktree remove /tmp/wt", &c).is_none());
    assert!(refused("ls /tmp", &c).is_none());
    assert!(refused("FOREMAIN_ALLOW=worktree-path git worktree add /tmp/wt", &c).is_none());
    // A session working under /tmp loses everything at a restart anyway.
    assert!(refused("git worktree add /tmp/b", &ctx("/tmp/repo")).is_none());
}
