//! Metamorphic guard tests (review finding G11): a command the guards
//! refuse must stay refused however it is wrapped, and the same text as
//! data must stay allowed. The replayed corpus checks fixed shapes; this
//! checks every refused command under every wrapping, including two levels
//! deep.

use foremain_core::guard::{Facts, GuardContext, WorktreeKind, check_shell};

/// No repositories anywhere: only the destructive-git guard speaks.
struct NoRepos;

impl Facts for NoRepos {
    fn worktree_kind(&self, _path: &str) -> WorktreeKind {
        WorktreeKind::NotWorktree
    }
    fn read_text(&self, _path: &str) -> Option<String> {
        None
    }
}

fn refused(cmd: &str) -> bool {
    let ctx = GuardContext::new("/w/plain");
    check_shell(&foremain_shell::parse(cmd), &ctx, &NoRepos).is_some()
}

/// Commands refused on their own (no quotes inside, so they nest in quotes).
const REFUSED: &[&str] = &[
    "git reset --hard",
    "git reset --hard origin/main",
    "git push --force origin main",
    "git push -f origin main",
    "git push origin +main",
    "git branch -D old",
    "git checkout -- .",
    "git restore .",
    "git clean -fdx",
    "git worktree remove --force wt",
    "rm -rf .git",
    "git -C /x reset --hard",
];

/// Ways to run a command; `{}` is the command.
const WRAPS: &[&str] = &[
    "{}",
    "bash -c '{}'",
    "sh -ec '{}'",
    "bash -euo pipefail -c '{}'",
    "bash -o pipefail -c '{}'",
    "zsh -c '{}'",
    "eval {}",
    "echo $({})",
    "echo `{}`",
    "cat <({})",
    "( {} )",
    "{ {}; }",
    "true; {}",
    "true && {}",
    "false || {}",
    "{} &",
    "if true; then {}; fi",
    "for i in 1; do {}; done",
    "f() { {}; }",
    "sudo {}",
    "sudo -u root {}",
    "doas -u root {}",
    "env A=1 {}",
    "env -C /x {}",
    "nohup {}",
    "nice -n 5 {}",
    "ionice -c 3 {}",
    "setsid {}",
    "stdbuf -o L {}",
    "timeout 5 {}",
    "time {}",
    "command {}",
    "exec -a name {}",
    "xargs {} < list",
    "find . -exec {} \\;",
    "bash <<'EOF'\n{}\nEOF",
    "cd /tmp && {}",
    "A=1 {}",
    "sudo A=1 {}",
];

/// The same text as data: never refused.
const DATA: &[&str] = &[
    "echo '{}'",
    "printf '%s\\n' '{}'",
    "# {}",
    "cat <<'EOF' > /tmp/notes\n{}\nEOF",
    "grep -n '{}' notes.txt",
];

fn wrap(w: &str, cmd: &str) -> String {
    w.replace("{}", cmd)
}

#[test]
fn refused_commands_stay_refused_under_every_wrapping() {
    let mut missed = Vec::new();
    for cmd in REFUSED {
        for w in WRAPS {
            let c = wrap(w, cmd);
            if !refused(&c) {
                missed.push(c);
            }
        }
    }
    assert!(
        missed.is_empty(),
        "{} allowed:\n{}",
        missed.len(),
        missed.join("\n")
    );
}

#[test]
fn two_levels_of_wrapping_are_still_refused() {
    // Outer wrappings that take any command; the inner one may hold quotes.
    let outer = [
        "sudo {}",
        "env A=1 {}",
        "( {} )",
        "true && {}",
        "timeout 5 {}",
    ];
    // An outer wrapper runs a simple command, so compound inner forms (`if`,
    // `for`, a function) and a bare `NAME=value` prefix, which bash would not
    // accept or would run as a program there, are left out.
    let simple = |w: &&&str| {
        !["if ", "for ", "f()", "{ ", "A=1 "]
            .iter()
            .any(|p| w.starts_with(p))
            && !w.starts_with("{} &")
    };
    let mut missed = Vec::new();
    for cmd in REFUSED {
        for inner in WRAPS.iter().filter(simple) {
            for o in outer {
                let c = wrap(o, &wrap(inner, cmd));
                if !refused(&c) {
                    missed.push(c);
                }
            }
        }
    }
    assert!(
        missed.is_empty(),
        "{} allowed:\n{}",
        missed.len(),
        missed.join("\n")
    );
}

#[test]
fn the_same_text_as_data_is_allowed() {
    let mut wrong = Vec::new();
    for cmd in REFUSED {
        for d in DATA {
            let c = wrap(d, cmd);
            if refused(&c) {
                wrong.push(c);
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} refused:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn the_override_applies_under_every_wrapping() {
    let mut wrong = Vec::new();
    for w in WRAPS {
        let c = wrap(w, "FOREMAIN_ALLOW=destructive-git git reset --hard");
        if refused(&c) {
            wrong.push(c);
        }
    }
    assert!(
        wrong.is_empty(),
        "{} refused:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}
