//! Fuzz the guard parser and the guards behind it (design 7.1): any input
//! must parse (or fall back) and be decided without a panic.

#![no_main]

use foremain_core::guard::{
    AgentRefsMode, Facts, GuardContext, RepoFacts, WorktreeKind, check_shell, check_write,
};
use libfuzzer_sys::fuzz_target;

struct NoFs;

impl Facts for NoFs {
    fn worktree_kind(&self, path: &str) -> WorktreeKind {
        if path.contains("/linked") {
            WorktreeKind::Linked
        } else {
            WorktreeKind::Main
        }
    }

    fn read_text(&self, path: &str) -> Option<String> {
        Some(format!("message for {path}"))
    }
}

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let parsed = foremain_shell::parse(text);
    let mut ctx = GuardContext::new("/w/repo");
    ctx.home = Some("/srv/alice".into());
    ctx.container_vm = true;
    ctx.agent_refs = AgentRefsMode::Strict;
    ctx.repo = Some(RepoFacts {
        master_root: "/w/repo".into(),
        marker: true,
        master_readonly: true,
        worktrees_dir: ".claude/worktrees".into(),
    });
    let _ = check_shell(&parsed, &ctx, &NoFs);
    let _ = check_write(text, "Edit", &ctx);
});
