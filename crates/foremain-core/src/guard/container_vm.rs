//! `guard.container-vm` (design 9, off by default): refuse starting Docker
//! Desktop or another container VM. A VM holds a large share of the
//! computer's memory and CPU for as long as it runs; starting one is the
//! person's decision, not a side effect of one task.

use super::{GuardContext, GuardId, Refusal, command_allows, override_line, shown};
use crate::command::{ParsedCommand, SimpleCommand, Word};

fn is_docker_app(s: &str) -> bool {
    let l = s.to_ascii_lowercase();
    let l = l.trim_end_matches('/');
    matches!(
        l,
        "docker" | "docker desktop" | "docker.app" | "dockerdesktop"
    ) || l.ends_with("/docker.app")
}

fn matched(cmd: &SimpleCommand) -> Option<&'static str> {
    let (_, argv) = cmd.effective();
    let words: Vec<&str> = argv.iter().map(Word::text).collect();
    match words.first().map(|w| crate::command::basename(w))? {
        "open" => {
            let mut i = 1;
            while i < words.len() {
                let w = words[i];
                if (w == "-a" || w == "-b")
                    && words.get(i + 1).is_some_and(|a: &&str| is_docker_app(a))
                {
                    return Some("open Docker Desktop");
                }
                if w.to_ascii_lowercase()
                    .trim_end_matches('/')
                    .ends_with("docker.app")
                {
                    return Some("open Docker Desktop");
                }
                i += 1;
            }
            None
        }
        "docker" if words.get(1) == Some(&"desktop") && words.get(2) == Some(&"start") => {
            Some("docker desktop start")
        }
        "colima" | "limactl" | "orb" | "orbctl" if words.get(1) == Some(&"start") => {
            Some("container VM start (colima, lima or OrbStack)")
        }
        _ => None,
    }
}

pub(super) fn check(parsed: &ParsedCommand, ctx: &GuardContext) -> Option<Refusal> {
    if !ctx.container_vm {
        return None;
    }
    for cmd in &parsed.commands {
        let Some(what) = matched(cmd) else { continue };
        if command_allows(cmd, GuardId::ContainerVm) {
            continue;
        }
        let text = format!(
            "Refused: {what}.\nCommand: {}\n\n\
Why: a container VM holds a large share of this computer's memory and CPU\n\
for as long as it runs, and every other session pays for it. Starting one\n\
is the person's decision, not a side effect of one task.\n\n\
Do not retry with the override on your own. Instead:\n\
  - Tell the person you need it and what for (an image build, a compose\n\
    stack), and let them start it.\n\
  - Prefer building on a remote host or in CI.\n\n\
{}",
            shown(cmd),
            override_line(GuardId::ContainerVm)
        );
        return Some(Refusal {
            guard: GuardId::ContainerVm,
            what: what.to_owned(),
            text,
        });
    }
    None
}
