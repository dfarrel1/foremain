//! `guard.wait-in-turn` (design 9 and 13.3, off by default): refuse a
//! foreground shell call that waits in a sleep loop, or in one long `sleep`,
//! and may run past three minutes.
//!
//! A session that waits inside its turn holds the turn for the whole wait,
//! and every return re-reads its whole context. Run in the background, the
//! same loop costs nothing while it waits, and the harness gives the session
//! a new turn when it exits.
//!
//! The guard refuses when both hold:
//!
//! - the command, or a `.sh` script it runs (`bash x.sh`, `sh x.sh`,
//!   `./x.sh`, `/path/x.sh`, `~/x.sh`), has a loop (`until`, `while`, `for`)
//!   and a `sleep N`, or runs `watch -...` or `foremain wait`; or the command
//!   itself runs a `sleep` of [`LONG_SLEEP_SECS`] or more in the foreground
//!   (`sleep 540; tail -1 run.log`);
//! - the call may run past [`MAX_FOREGROUND_MS`]: its own time limit, or the
//!   harness's default when it gave none, is above it.
//!
//! It acts only on a call whose harness can run it in the background
//! ([`ShellCall`]); a background call passes. One command passes with
//! `FOREMAIN_ALLOW=wait-in-turn` in front of it. The
//! caller handles the on and off switches.
//!
//! No I/O here: a script's text is read through [`Facts::read_text`].

use std::sync::LazyLock;

use regex::Regex;

use super::{Facts, GuardContext, GuardId, Refusal, command_allows, override_line};
use crate::command::{Origin, ParsedCommand};
use crate::event::ShellCall;

/// A foreground call that may run longer than this, in milliseconds, is
/// checked.
pub const MAX_FOREGROUND_MS: u64 = 180_000;

/// One foreground `sleep` this long, in seconds, is a wait with no loop.
pub const LONG_SLEEP_SECS: f64 = 180.0;

/// Claude Code's default time limit for a shell call, used when neither the
/// call nor `BASH_DEFAULT_TIMEOUT_MS` gives one.
pub const DEFAULT_TIMEOUT_MS: u64 = 120_000;

/// Scripts larger than this are not read.
pub const MAX_SCRIPT_BYTES: usize = 64 * 1024;

/// The characters that may come before a keyword: start, space, a command
/// separator, an opening parenthesis, a backtick or a quote.
const BEFORE: &str = r#"(?:^|[\s;&|(`"'])"#;

static LOOP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"{BEFORE}(?:until|while|for)\s")).expect("static regex"));
static SLEEP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"{BEFORE}sleep\s+[0-9]")).expect("static regex"));
static WATCH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"{BEFORE}watch\s+-")).expect("static regex"));
static FOREMAIN_WAIT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"{BEFORE}(?:\S*/)?foremain\s+wait\s")).expect("static regex")
});
/// A script the command runs: an optional `bash` or `sh`, then a path that
/// starts with `~`, `.` or `/` and ends in `.sh`.
static SCRIPT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:^|[\s;&|(])(?:(?:bash|sh)\s+)?([~./][^\s;&|)]*\.sh)").expect("static regex")
});
/// A `sleep` that the shell waits for: what follows it is the end of the
/// command, not `&`.
static HELD_SLEEP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"{BEFORE}sleep\s+[0-9][0-9.]*[smhd]?[ \t]*(?:;|&&|\|\||\n|$)"
    ))
    .expect("static regex")
});
/// A subshell or group put in the background: `) &` or `} &`.
static GROUP_BACKGROUND: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[)}]\s*&(?:[^&>]|$)").expect("static regex"));
static OVERRIDE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?:^|[\s;&|(])FOREMAIN_ALLOW=['"]?[A-Za-z0-9_.,-]*\bwait-in-turn\b"#)
        .expect("static regex")
});

/// True when `text` has a loop with a `sleep N` in it, or runs `watch -...`
/// or `foremain wait`.
pub fn is_wait(text: &str) -> bool {
    (LOOP.is_match(text) && SLEEP.is_match(text))
        || WATCH.is_match(text)
        || FOREMAIN_WAIT.is_match(text)
}

/// The seconds a `sleep` operand names (`90`, `1.5m`, `2h`).
fn seconds(operand: &str) -> Option<f64> {
    let (number, unit) = match operand.chars().last()? {
        's' => (&operand[..operand.len() - 1], 1.0),
        'm' => (&operand[..operand.len() - 1], 60.0),
        'h' => (&operand[..operand.len() - 1], 3_600.0),
        'd' => (&operand[..operand.len() - 1], 86_400.0),
        _ => (operand, 1.0),
    };
    number.parse::<f64>().ok().map(|n| n * unit)
}

/// True when the command itself holds the turn in one long `sleep`. The
/// parsed commands say that a `sleep` runs, so one written into a file or a
/// message does not count; the text says that the shell waits for it.
fn long_sleep(command: &str, parsed: &ParsedCommand) -> bool {
    let runs = parsed.commands.iter().any(|c| {
        c.origin == Origin::TopLevel
            && c.name() == Some("sleep")
            && c.effective()
                .1
                .iter()
                .skip(1)
                .filter_map(|w| w.literal.as_deref().and_then(seconds))
                .sum::<f64>()
                >= LONG_SLEEP_SECS
    });
    runs && HELD_SLEEP
        .find(command)
        .is_some_and(|m| !GROUP_BACKGROUND.is_match(&command[m.end()..]))
}

/// The scripts a command runs, as written.
fn scripts(command: &str) -> impl Iterator<Item = &str> {
    SCRIPT
        .captures_iter(command)
        .filter_map(|c| c.get(1).map(|m| m.as_str()))
}

/// Where a wait was found.
enum Wait {
    /// `foremain wait` in the command.
    Foremain,
    /// In the command itself.
    Command,
    /// One long `sleep` in the command itself.
    Sleep,
    /// In a script the command runs (absolute path).
    Script(String),
}

/// Where the wait is: the command itself, or the first script it runs that
/// waits.
fn wait_in(
    command: &str,
    parsed: &ParsedCommand,
    ctx: &GuardContext,
    facts: &dyn Facts,
) -> Option<Wait> {
    if FOREMAIN_WAIT.is_match(command) {
        return Some(Wait::Foremain);
    }
    if is_wait(command) {
        return Some(Wait::Command);
    }
    if long_sleep(command, parsed) {
        return Some(Wait::Sleep);
    }
    for word in scripts(command) {
        let Some(path) = ctx.resolve(&ctx.cwd, word) else {
            continue;
        };
        let Some(text) = facts.read_text(&path) else {
            continue;
        };
        if text.len() <= MAX_SCRIPT_BYTES && is_wait(&text) {
            return Some(Wait::Script(path));
        }
    }
    None
}

/// True when the command carries the one-command override.
fn allowed(command: &str, parsed: &ParsedCommand) -> bool {
    OVERRIDE.is_match(command)
        || parsed
            .commands
            .iter()
            .any(|c| command_allows(c, GuardId::WaitInTurn))
}

fn shown(command: &str) -> String {
    let line = command.trim().replace('\n', "\\n");
    if line.chars().count() > 160 {
        format!("{}...", line.chars().take(157).collect::<String>())
    } else {
        line
    }
}

/// Decide a shell call. `default_timeout_ms` is the harness's time limit for
/// a call that gives none.
pub fn check(
    command: &str,
    parsed: &ParsedCommand,
    call: ShellCall,
    default_timeout_ms: u64,
    ctx: &GuardContext,
    facts: &dyn Facts,
) -> Option<Refusal> {
    if call.background {
        return None;
    }
    let limit_ms = call.timeout_ms.unwrap_or(default_timeout_ms);
    if limit_ms <= MAX_FOREGROUND_MS {
        return None;
    }
    let wait = wait_in(command, parsed, ctx, facts)?;
    if allowed(command, parsed) {
        return None;
    }
    let secs = limit_ms / 1000;
    let what = match &wait {
        Wait::Script(p) => format!("a foreground sleep loop (in {p}) with a {secs} s time limit"),
        Wait::Command => format!("a foreground sleep loop with a {secs} s time limit"),
        Wait::Sleep => format!("a long foreground `sleep` with a {secs} s time limit"),
        Wait::Foremain => format!("a foreground `foremain wait` with a {secs} s time limit"),
    };
    let text = format!(
        "Refused: {what}.\nCommand: {}\n\n\
Why: waiting inside the turn holds the session for the whole wait, and every\n\
return re-reads its whole context.\n\n\
Instead: run it in the background (run_in_background: true); you get a new\n\
turn, with its output, when it exits. To wait for one change, use\n\
`foremain wait`, which exits with one line when the state changes:\n\
  foremain wait pr <n> checks|merged\n\
  foremain wait job <name>\n\
  foremain wait bus --from <session|agent>\n\
  foremain wait file <path> --match '<regex>'\n\
For another condition, make the loop exit on it. For a stream of events, use\n\
a monitor tool.\n\n\
If this wait must hold the turn (a headless run that ends when its turn\n\
ends), set FOREMAIN_WAIT_GUARD=off for the run.\n{}",
        shown(command),
        override_line(GuardId::WaitInTurn)
    );
    Some(Refusal {
        guard: GuardId::WaitInTurn,
        what,
        text,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::command::{ParseStatus, SimpleCommand, Word};
    use crate::guard::WorktreeKind;

    /// Files by absolute path.
    #[derive(Default)]
    struct Table(HashMap<String, String>);

    impl Facts for Table {
        fn worktree_kind(&self, _: &str) -> WorktreeKind {
            WorktreeKind::NotWorktree
        }
        fn read_text(&self, path: &str) -> Option<String> {
            self.0.get(path).cloned()
        }
    }

    const UNTIL: &str =
        "timeout 590 bash -c 'until [ -f ~/x.done ]; do sleep 30; done'; cat ~/x.done";

    fn parsed(commands: Vec<SimpleCommand>) -> ParsedCommand {
        ParsedCommand {
            status: ParseStatus::Parsed,
            commands,
        }
    }

    fn ctx() -> GuardContext {
        let mut c = GuardContext::new("/w");
        c.home = Some("/h".into());
        c
    }

    fn fg(timeout_ms: Option<u64>) -> ShellCall {
        ShellCall {
            timeout_ms,
            background: false,
        }
    }

    fn decide(cmd: &str, call: ShellCall, default_ms: u64, files: &Table) -> &'static str {
        match check(cmd, &parsed(Vec::new()), call, default_ms, &ctx(), files) {
            Some(r) => {
                assert_eq!(r.guard, GuardId::WaitInTurn);
                assert!(r.text.contains("FOREMAIN_ALLOW=wait-in-turn"), "{}", r.text);
                assert!(r.text.contains("run_in_background: true"), "{}", r.text);
                "deny"
            }
            None => "allow",
        }
    }

    #[test]
    fn waits_are_found_in_the_text() {
        assert!(is_wait(UNTIL));
        assert!(is_wait(
            "for i in $(seq 1 50); do [ -f j/run5.done ] && break; sleep 10; done"
        ));
        assert!(is_wait("watch -n 30 gh pr checks 12"));
        assert!(is_wait("#!/bin/bash\nwhile true; do\n  sleep 30\ndone\n"));
        assert!(!is_wait("for f in *.md; do wc -l \"$f\"; done"));
        assert!(!is_wait("make deploy && sleep 5 && curl -fsS localhost"));
        assert!(!is_wait("watch the log"));
        assert!(!is_wait("echo forever; sleeper 5"));
        assert!(is_wait("foremain wait pr 12 checks"));
        assert!(is_wait(
            "cd x && ~/.local/bin/foremain wait file out.log --match done"
        ));
        assert!(!is_wait("foremain waiting"));
        assert!(!is_wait("echo foremain-wait"));
    }

    #[test]
    fn scripts_are_read_from_the_command() {
        let got: Vec<&str> =
            scripts("bash /s/a.sh && sh ./b.sh; ~/c.sh x | tee out.sh; ./d.sh.bak").collect();
        assert_eq!(got, vec!["/s/a.sh", "./b.sh", "~/c.sh", "./d.sh"]);
    }

    #[test]
    fn decisions() {
        let mut files = Table::default();
        files.0.insert(
            "/s/watch.sh".into(),
            "#!/bin/bash\nwhile true; do\n  [ -f /tmp/x.done ] && break\n  sleep 30\ndone\n".into(),
        );
        files
            .0
            .insert("/w/build.sh".into(), "#!/bin/bash\necho hello\n".into());
        files.0.insert(
            "/h/big.sh".into(),
            format!(
                "while true; do sleep 1; done\n{}",
                "#".repeat(MAX_SCRIPT_BYTES)
            ),
        );
        let d = DEFAULT_TIMEOUT_MS;
        assert_eq!(decide(UNTIL, fg(None), d, &files), "allow");
        assert_eq!(decide(UNTIL, fg(Some(120_000)), d, &files), "allow");
        assert_eq!(decide(UNTIL, fg(Some(180_000)), d, &files), "allow");
        let bg = ShellCall {
            timeout_ms: Some(600_000),
            background: true,
        };
        assert_eq!(decide(UNTIL, bg, d, &files), "allow");
        assert_eq!(decide(UNTIL, fg(Some(180_001)), d, &files), "deny");
        assert_eq!(decide(UNTIL, fg(None), 600_000, &files), "deny");
        assert_eq!(
            decide("bash /s/watch.sh", fg(Some(600_000)), d, &files),
            "deny"
        );
        assert_eq!(decide("./build.sh", fg(Some(600_000)), d, &files), "allow");
        assert_eq!(decide("~/big.sh", fg(Some(600_000)), d, &files), "allow");
        assert_eq!(
            decide("bash /s/missing.sh", fg(Some(600_000)), d, &files),
            "allow"
        );
        for over in [
            format!("FOREMAIN_ALLOW=wait-in-turn {UNTIL}"),
            format!("FOREMAIN_ALLOW=inchworm,wait-in-turn {UNTIL}"),
        ] {
            assert_eq!(decide(&over, fg(Some(600_000)), d, &files), "allow");
        }
        assert_eq!(
            decide(
                &format!("FOREMAIN_ALLOW=inchworm {UNTIL}"),
                fg(Some(600_000)),
                d,
                &files
            ),
            "deny"
        );
    }

    /// Decide `cmd` with `words` as its parsed commands.
    fn decide_parsed(cmd: &str, words: &[&[&str]], call: ShellCall) -> Option<String> {
        let commands = words.iter().map(|w| SimpleCommand::from_words(w)).collect();
        check(
            cmd,
            &parsed(commands),
            call,
            DEFAULT_TIMEOUT_MS,
            &ctx(),
            &Table::default(),
        )
        .map(|r| r.what)
    }

    #[test]
    fn one_long_foreground_sleep_is_a_wait() {
        let long = fg(Some(600_000));
        let sleep_540: &[&[&str]] = &[&["sleep", "540"], &["tail", "-1", "run.log"]];
        assert_eq!(
            decide_parsed("sleep 540; tail -1 run.log", sleep_540, long).as_deref(),
            Some("a long foreground `sleep` with a 600 s time limit")
        );
        assert!(decide_parsed("cd /x && sleep 3m", &[&["sleep", "3m"]], long).is_some());
        assert!(
            decide_parsed(
                "(./run.sh > log 2>&1 &); sleep 180; tail log",
                &[&["./run.sh"], &["sleep", "180"], &["tail", "log"]],
                long
            )
            .is_some()
        );
        for (cmd, words) in [
            ("sleep 170; tail -1 run.log", &["sleep", "170"][..]),
            ("sleep 300 & ./serve", &["sleep", "300"][..]),
            ("(sleep 300; kill 12) & ./serve", &["sleep", "300"][..]),
            (
                "FOREMAIN_ALLOW=wait-in-turn sleep 300",
                &["sleep", "300"][..],
            ),
            (
                "echo 'then: sleep 300' > notes",
                &["echo", "then: sleep 300"][..],
            ),
        ] {
            assert_eq!(decide_parsed(cmd, &[words], long), None, "{cmd}");
        }
        let bg = ShellCall {
            timeout_ms: Some(600_000),
            background: true,
        };
        assert_eq!(decide_parsed("sleep 540", &[&["sleep", "540"]], bg), None);
        assert_eq!(
            decide_parsed("sleep 540", &[&["sleep", "540"]], fg(None)),
            None
        );
    }

    #[test]
    fn a_parsed_override_counts() {
        let mut cmd = SimpleCommand::from_words(&["bash", "/s/watch.sh"]);
        cmd.assignments
            .push(("FOREMAIN_ALLOW".into(), Word::lit("wait-in-turn")));
        assert!(allowed("X=1 \"$S\"/watch.sh", &parsed(vec![cmd])));
    }

    #[test]
    fn the_refusal_names_the_script_and_the_limit() {
        let mut files = Table::default();
        files.0.insert(
            "/w/poll.sh".into(),
            "until gh run view 1 --exit-status; do sleep 60; done".into(),
        );
        let r = check(
            "./poll.sh",
            &parsed(Vec::new()),
            fg(Some(600_000)),
            DEFAULT_TIMEOUT_MS,
            &ctx(),
            &files,
        )
        .unwrap();
        assert_eq!(
            r.what,
            "a foreground sleep loop (in /w/poll.sh) with a 600 s time limit"
        );
        assert!(r.text.starts_with("Refused: "), "{}", r.text);
        assert!(r.text.contains("FOREMAIN_WAIT_GUARD=off"), "{}", r.text);
        assert!(
            r.text.contains("foremain wait pr <n> checks|merged"),
            "{}",
            r.text
        );
    }

    #[test]
    fn a_foreground_foremain_wait_past_the_limit_is_refused_like_a_loop() {
        let files = Table::default();
        let run = |cmd: &str, call: ShellCall| {
            check(
                cmd,
                &parsed(Vec::new()),
                call,
                DEFAULT_TIMEOUT_MS,
                &ctx(),
                &files,
            )
        };
        let r = run("foremain wait pr 12 checks", fg(Some(600_000))).unwrap();
        assert_eq!(
            r.what,
            "a foreground `foremain wait` with a 600 s time limit"
        );
        let bg = ShellCall {
            timeout_ms: Some(600_000),
            background: true,
        };
        assert!(run("foremain wait pr 12 checks", bg).is_none());
        assert!(run("foremain wait file out.log --timeout 60s", fg(Some(90_000))).is_none());
    }
}
