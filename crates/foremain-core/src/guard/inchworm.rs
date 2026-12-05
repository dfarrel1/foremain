//! `guard.inchworm` (design 9 and 13.3): refuse to start a long run in an
//! area of the person's *stable* unless this session has a fresh probe record.
//!
//! The inchworm practice (design 16): before a slow step, probe each seam it
//! crosses with a check that takes seconds. Whether a step wants an answer or
//! an effect is a judgment every agent makes; this guard does not make it.
//! It acts only on the stable, a file the person keeps of work areas where
//! history has shown large time loss from running the whole flow before
//! probing its seams. Each line carries its evidence, and a line is added
//! after the fact, never by guess. No stable, nothing gated.
//!
//! The stable is tab-separated, one area per line:
//!
//! ```text
//! <regex on one command segment> <TAB> <what it is> <TAB> <the evidence> [<TAB> resubmission]
//! ```
//!
//! A matched command is refused unless this session's probe record
//!
//! - was written in the last 45 minutes (by default),
//! - has a line `RUN: <what is about to start>`,
//! - has at least 3 lines `PROBE <seam> :: <the seconds-long check> -> pass`,
//! - has no line ending `-> FAIL`.
//!
//! A line whose fourth column is `resubmission` (or `mode=resubmission`)
//! matches a job submission instead: it is refused only when the job script
//! is identical to a failed job in the failure ledger (the rule of
//! [`crate::resubmit`]), and then the record needs a line `CHANGED: <what
//! changed since the failure>`, at least one passing `PROBE` line (the
//! failing step, probed alone), and no failed one.
//!
//! One command passes with `INCHWORM_OK=1 INCHWORM_REASON='<why>'` or
//! `FOREMAIN_ALLOW=inchworm` in front of it. The caller handles the off
//! switches and logs the decision.
//!
//! No I/O here: the stable's text comes in, and files (the record, the job
//! script, the ledger) are read through [`Files`].

use std::sync::LazyLock;

use regex::Regex;

use super::{GuardId, Refusal, command_allows};
use crate::command::ParsedCommand;
use crate::path;
use crate::resubmit;

/// Default largest age of a probe record, in seconds.
pub const MAX_AGE_SECS: i64 = 45 * 60;

/// Passing `PROBE` lines a record needs for an ordinary stable line.
pub const MIN_PROBES: usize = 3;

/// Commands that read, copy or inspect and never start a run. A segment whose
/// first word is one of these is not checked against an ordinary stable line.
const READERS: &[&str] = &[
    "grep",
    "egrep",
    "rg",
    "sed",
    "awk",
    "cat",
    "ls",
    "tail",
    "head",
    "wc",
    "stat",
    "less",
    "diff",
    "git",
    "gh",
    "shellcheck",
    "chmod",
    "echo",
    "printf",
    "cp",
    "file",
    "find",
    "cut",
    "sort",
    "tee",
    "touch",
    "mkdir",
    "rm",
    "test",
    "[",
    "which",
    "command",
    "type",
    "tar",
    "sha256sum",
    "open",
    "date",
    "true",
    "scp",
    "rsync",
    "ssh",
];

/// Flags that make a run a rehearsal, a check or help.
static HARMLESS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"--dry-run|--mock\b|--help\b|--preflight\b|--verify\b|--to\s+1\b|\bbash\s+-n\b|py_compile",
    )
    .expect("static regex")
});
/// The start of a here-document: its body is text, not commands.
static HEREDOC: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"<<-?\s*['"]?\w+['"]?"#).expect("static regex"));
static SEGMENT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"&&|\|\||[;|\n]").expect("static regex"));
static ASSIGNMENT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z_][A-Za-z0-9_]*=").expect("static regex"));
static QUEUE_DIR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:^|/)queue/").expect("static regex"));
static INCHWORM_OK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\bINCHWORM_OK=1\b").expect("static regex"));
static INCHWORM_REASON: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"INCHWORM_REASON=(?:'([^']*)'|"([^"]*)")"#).expect("static regex")
});
static FOREMAIN_ALLOW: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?:^|[\s;&|(])FOREMAIN_ALLOW=['"]?[A-Za-z0-9_.,-]*\binchworm\b"#)
        .expect("static regex")
});
static RUN_LINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^RUN: \S").expect("static regex"));
static CHANGED_LINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^CHANGED: \S").expect("static regex"));
static PROBE_PASS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^PROBE .+ :: .+ -> pass\s*$").expect("static regex"));
static PROBE_FAIL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)-> FAIL\s*$").expect("static regex"));

/// One area of the stable.
#[derive(Debug, Clone)]
pub struct StableLine {
    /// Matched against one command segment.
    pub pattern: Regex,
    /// What a matching command starts, for messages.
    pub what: String,
    /// Why the area is in the stable.
    pub evidence: String,
    /// The line gates resubmissions of failed jobs.
    pub resubmission: bool,
}

/// The stable: the areas the guard acts on.
#[derive(Debug, Clone, Default)]
pub struct Stable {
    /// Its lines, in file order.
    pub lines: Vec<StableLine>,
}

impl Stable {
    /// Parse the stable's text. Blank lines and `#` comments are skipped; a
    /// line with fewer than two columns or a pattern that does not compile is
    /// skipped and named in the second value, so the rest still apply.
    pub fn parse(text: &str) -> (Self, Vec<String>) {
        let mut lines = Vec::new();
        let mut errors = Vec::new();
        for (n, line) in text.lines().enumerate() {
            if line.trim().is_empty() || line.starts_with('#') {
                continue;
            }
            let parts: Vec<&str> = line.trim_end_matches('\r').split('\t').collect();
            if parts.len() < 2 {
                errors.push(format!(
                    "line {}: fewer than two tab-separated columns",
                    n + 1
                ));
                continue;
            }
            let pattern = match Regex::new(parts[0]) {
                Ok(r) => r,
                Err(e) => {
                    let first = e.to_string().lines().last().unwrap_or("").trim().to_owned();
                    errors.push(format!(
                        "line {}: the pattern does not compile: {first}",
                        n + 1
                    ));
                    continue;
                }
            };
            let mode = parts.get(3).map_or("", |m| m.trim());
            lines.push(StableLine {
                pattern,
                what: parts[1].to_owned(),
                evidence: parts.get(2).map_or("", |e| e).to_owned(),
                resubmission: matches!(mode, "resubmission" | "mode=resubmission"),
            });
        }
        (Self { lines }, errors)
    }

    /// True when no line applies.
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }
}

/// The files the guard reads, by absolute path.
pub trait Files {
    /// A file's bytes; `None` when it is missing, unreadable or a directory.
    fn read(&self, path: &str) -> Option<Vec<u8>>;
    /// Seconds since the file was last written; `None` when it is missing.
    fn age_secs(&self, path: &str) -> Option<i64>;
    /// True when `path` is a directory.
    fn is_dir(&self, path: &str) -> bool;
}

/// Where things are, for one decision.
#[derive(Debug, Clone)]
pub struct Settings {
    /// The session's working directory (absolute), for relative paths.
    pub cwd: String,
    /// The person's home, for `~`.
    pub home: Option<String>,
    /// This session's probe record (absolute).
    pub record: String,
    /// The file that switches the guard off, for the refusal text.
    pub off_file: String,
    /// The failure ledger (absolute), for `resubmission` lines.
    pub ledger: Option<String>,
    /// The directory holding `<job name>/failure-tail` of failed jobs, shown
    /// in a resubmission refusal when set.
    pub done_dir: Option<String>,
    /// Largest age of a probe record, in seconds.
    pub max_age_secs: i64,
}

/// What the guard decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// No stable line matched.
    NotGated,
    /// A stable line matched and the probe record satisfies it.
    Allow {
        /// What the command starts.
        what: String,
    },
    /// A stable line matched and the command carries the one-command bypass.
    Bypass {
        /// What the command starts.
        what: String,
        /// `INCHWORM_REASON`, or what the bypass was.
        reason: String,
    },
    /// Refused.
    Refuse(Refusal),
}

/// A matched stable line.
struct Hit<'a> {
    line: &'a StableLine,
    segment: String,
    /// Key and failed jobs, for a resubmission.
    resub: Option<(String, Vec<resubmit::FailedJob>)>,
}

/// Split one segment into shell words: single and double quotes and
/// backslashes as a POSIX shell reads them, no expansion. Unbalanced quotes
/// fall back to splitting on whitespace.
pub fn shell_words(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(x) => cur.push(x),
                        None => return s.split_whitespace().map(str::to_owned).collect(),
                    }
                }
            }
            '"' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(x @ ('"' | '\\' | '$' | '`')) => cur.push(x),
                            Some(x) => {
                                cur.push('\\');
                                cur.push(x);
                            }
                            None => return s.split_whitespace().map(str::to_owned).collect(),
                        },
                        Some(x) => cur.push(x),
                        None => return s.split_whitespace().map(str::to_owned).collect(),
                    }
                }
            }
            '\\' => {
                in_word = true;
                if let Some(x) = chars.next() {
                    cur.push(x);
                }
            }
            c if c.is_whitespace() => {
                if in_word {
                    out.push(std::mem::take(&mut cur));
                    in_word = false;
                }
            }
            c => {
                in_word = true;
                cur.push(c);
            }
        }
    }
    if in_word {
        out.push(cur);
    }
    out
}

/// The command text before any here-document body.
fn head(command: &str) -> &str {
    HEREDOC
        .find(command)
        .map_or(command, |m| &command[..m.start()])
}

fn segments(head: &str) -> impl Iterator<Item = &str> {
    SEGMENT
        .split(head)
        .map(|s| s.trim().trim_start_matches('(').trim())
}

/// Resolve a path word: `~`, `$HOME` and `${HOME}` expanded, relative paths
/// against the session's directory.
fn resolve(word: &str, s: &Settings) -> Option<String> {
    let w = match s.home.as_deref() {
        Some(h) => {
            if let Some(rest) = word.strip_prefix("${HOME}") {
                format!("{h}{rest}")
            } else if let Some(rest) = word.strip_prefix("$HOME") {
                format!("{h}{rest}")
            } else {
                word.to_owned()
            }
        }
        None => word.to_owned(),
    };
    let w = path::expand_tilde(&w, s.home.as_deref())?;
    Some(path::normalize(&path::join(&s.cwd, &w)))
}

/// A job script's bytes, when `word` names a file or a directory holding
/// `run.sh`.
fn script_bytes(word: &str, s: &Settings, files: &dyn Files) -> Option<Vec<u8>> {
    let p = resolve(word, s)?;
    let p = if files.is_dir(&p) {
        path::join(&p, "run.sh")
    } else {
        p
    };
    files.read(&p)
}

/// The job script a submission segment queues: for `cp`, `mv` or `install`
/// whose destination the line matches, the source; otherwise the first
/// operand after the word the line matches that names a file (or a
/// directory holding `run.sh`).
fn submitted_script(
    segment: &str,
    pattern: &Regex,
    s: &Settings,
    files: &dyn Files,
) -> Option<Vec<u8>> {
    let words: Vec<String> = shell_words(segment)
        .into_iter()
        .filter(|w| !ASSIGNMENT.is_match(w))
        .collect();
    let first = crate::command::basename(words.first()?);
    let operands: Vec<&String> = words[1..].iter().filter(|w| !w.starts_with('-')).collect();
    if matches!(first, "cp" | "mv" | "install")
        && operands.len() >= 2
        && operands.last().is_some_and(|d| pattern.is_match(d))
    {
        return script_bytes(operands[0], s, files);
    }
    let at = words.iter().position(|w| pattern.is_match(w))?;
    words[at + 1..]
        .iter()
        .filter(|w| !w.starts_with('-'))
        .find_map(|w| script_bytes(w, s, files))
}

/// The first resubmission of a failed job in the command.
fn resubmission<'a>(
    head: &str,
    stable: &'a Stable,
    s: &Settings,
    files: &dyn Files,
) -> Option<Hit<'a>> {
    let ledger = s.ledger.as_deref()?;
    let mut rows: Option<Vec<resubmit::FailedJob>> = None;
    for seg in segments(head) {
        for line in stable.lines.iter().filter(|l| l.resubmission) {
            if !line.pattern.is_match(seg) {
                continue;
            }
            let Some(bytes) = submitted_script(seg, &line.pattern, s, files) else {
                continue;
            };
            let key = resubmit::job_key(&bytes);
            let all = rows.get_or_insert_with(|| {
                files
                    .read(ledger)
                    .map_or_default(|b| resubmit::parse_ledger(&String::from_utf8_lossy(&b)))
            });
            let failed: Vec<resubmit::FailedJob> = resubmit::failed_with_key(all, &key)
                .into_iter()
                .cloned()
                .collect();
            if !failed.is_empty() {
                return Some(Hit {
                    line,
                    segment: seg.to_owned(),
                    resub: Some((key, failed)),
                });
            }
        }
    }
    None
}

/// The first segment that starts an ordinary stable area.
fn long_run<'a>(head: &str, stable: &'a Stable) -> Option<Hit<'a>> {
    for seg in segments(head) {
        if seg.is_empty() || HARMLESS.is_match(seg) {
            continue;
        }
        let words: Vec<&str> = seg
            .split_whitespace()
            .filter(|w| !ASSIGNMENT.is_match(w))
            .collect();
        let first = words.first().map_or("", |w| crate::command::basename(w));
        if READERS.contains(&first) {
            continue;
        }
        // Moving a script into a queue directory starts it; any other move
        // does not.
        if first == "mv"
            && !words
                .last()
                .is_some_and(|d| words.len() > 2 && QUEUE_DIR.is_match(d))
        {
            continue;
        }
        // Building or testing a tool is not running it.
        if first == "cargo" && !format!("{seg} ").contains(" run ") {
            continue;
        }
        if let Some(line) = stable
            .lines
            .iter()
            .find(|l| !l.resubmission && l.pattern.is_match(seg))
        {
            return Some(Hit {
                line,
                segment: seg.to_owned(),
                resub: None,
            });
        }
    }
    None
}

/// The one-command bypass the command carries, if any.
fn bypass(head: &str, parsed: &ParsedCommand) -> Option<String> {
    if INCHWORM_OK.is_match(head) {
        let why = INCHWORM_REASON
            .captures(head)
            .and_then(|c| c.get(1).or_else(|| c.get(2)))
            .map_or_else(|| "no reason given".to_owned(), |m| m.as_str().to_owned());
        return Some(why);
    }
    if FOREMAIN_ALLOW.is_match(head)
        || parsed
            .commands
            .iter()
            .any(|c| command_allows(c, GuardId::Inchworm))
    {
        let why = INCHWORM_REASON
            .captures(head)
            .and_then(|c| c.get(1).or_else(|| c.get(2)))
            .map_or_else(
                || "FOREMAIN_ALLOW=inchworm".to_owned(),
                |m| m.as_str().to_owned(),
            );
        return Some(why);
    }
    None
}

/// What is wrong with the probe record, for this hit.
fn problems(s: &Settings, files: &dyn Files, resub: bool) -> Vec<String> {
    let mut out = Vec::new();
    let age = files.age_secs(&s.record);
    let text = files
        .read(&s.record)
        .map(|b| String::from_utf8_lossy(&b).into_owned());
    let Some(text) = text else {
        out.push(format!("there is no probe record at {}", s.record));
        return out;
    };
    if let Some(age) = age
        && age > s.max_age_secs
    {
        out.push(format!(
            "the probe record is {} minutes old (limit {})",
            age / 60,
            s.max_age_secs / 60
        ));
    }
    let passes = PROBE_PASS.find_iter(&text).count();
    if resub {
        if !CHANGED_LINE.is_match(&text) {
            out.push(
                "the record has no 'CHANGED: <what changed since the failure>' line".to_owned(),
            );
        }
        if passes == 0 {
            out.push("the record holds no passing probe of the failing step".to_owned());
        }
    } else {
        if !RUN_LINE.is_match(&text) {
            out.push("the record has no 'RUN: <what is about to start>' line".to_owned());
        }
        if passes < MIN_PROBES {
            out.push(format!(
                "the record holds {passes} passing probe line(s); at least {MIN_PROBES} are needed"
            ));
        }
    }
    if PROBE_FAIL.is_match(&text) {
        out.push("the record holds a probe that FAILED; fix it and probe again".to_owned());
    }
    out
}

fn bypass_line() -> String {
    format!(
        "One command: INCHWORM_OK=1 INCHWORM_REASON='<why>' in front of it, or the one-shot override:\n  FOREMAIN_ALLOW={} <command>",
        GuardId::Inchworm.id()
    )
}

fn refusal_text(hit: &Hit, problems: &[String], s: &Settings, files: &dyn Files) -> String {
    let problems = problems.join("; ");
    let shown = if hit.segment.chars().count() > 160 {
        format!("{}...", hit.segment.chars().take(157).collect::<String>())
    } else {
        hit.segment.clone()
    };
    if let Some((key, failed)) = &hit.resub {
        let last = failed.last().map_or("", |j| j.name.as_str());
        let jobs: Vec<String> = failed
            .iter()
            .map(|j| format!("{} (exit {})", j.name, j.exit))
            .collect();
        let tail = s
            .done_dir
            .as_deref()
            .and_then(|d| files.read(&path::join(&path::join(d, last), "failure-tail")))
            .map(|b| String::from_utf8_lossy(&b).trim_end().to_owned())
            .filter(|t| !t.is_empty());
        let tail = tail.map_or_else(
            || format!("The failure tail of {last} is not kept here: read that job's log.\n"),
            |t| {
                let lines: Vec<String> = t.lines().map(|l| format!("  | {l}")).collect();
                format!("The failure tail of {last}:\n{}\n", lines.join("\n"))
            },
        );
        return format!(
            "Refused: this submits a job identical (definition, commits, inputs: script key {key}) to {} job(s) that already failed: {}; and {problems}.\n\
Command: {shown}\n\
Why: it is in the stable because {}.\n\
{tail}\
Instead: find the failing step in that job's log and probe it alone, in seconds.\n\
If the script needs no change because something outside it changed, write to {}:\n  \
CHANGED: <what changed since the failure>\n  \
PROBE <the failing step> :: <the check you ran> -> pass\n\
and submit with a rerun reason that names what changed.\n\
Otherwise change the script (commit, inputs, definition) and submit it under a new name.\n\
{}",
            failed.len(),
            jobs.join(", "),
            hit.line.evidence,
            s.record,
            bypass_line()
        );
    }
    format!(
        "Refused: this command starts {}, and {problems}.\n\
Command: {shown}\n\
Why: it is in the stable because {}.\n\
Instead: before a long run, probe each seam it crosses with a check that takes seconds: the inputs it reads,\n\
the store it writes, each host it reaches, each tool it loads, the step that failed last time, run alone.\n\
Write the real results to {} as:\n  \
RUN: <what is about to start>\n  \
PROBE <seam> :: <the check you ran> -> pass\n\
A probe that fails is the finding: fix it, probe again, then start the run.\n\
{}\nOff: touch {}",
        hit.line.what,
        hit.line.evidence,
        s.record,
        bypass_line(),
        s.off_file
    )
}

/// Decide one shell command (`command` as received, `parsed` its parse).
pub fn check(
    command: &str,
    parsed: &ParsedCommand,
    stable: &Stable,
    s: &Settings,
    files: &dyn Files,
) -> Decision {
    if stable.is_empty() {
        return Decision::NotGated;
    }
    let head = head(command);
    let Some(hit) = resubmission(head, stable, s, files).or_else(|| long_run(head, stable)) else {
        return Decision::NotGated;
    };
    let what = hit.line.what.clone();
    if let Some(reason) = bypass(head, parsed) {
        return Decision::Bypass { what, reason };
    }
    let problems = problems(s, files, hit.resub.is_some());
    if problems.is_empty() {
        return Decision::Allow { what };
    }
    Decision::Refuse(Refusal {
        guard: GuardId::Inchworm,
        what: format!("start {what} without a fresh probe record"),
        text: refusal_text(&hit, &problems, s, files),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[derive(Debug, Default)]
    struct Table {
        files: HashMap<String, (Vec<u8>, i64)>,
        dirs: Vec<String>,
    }

    impl Files for Table {
        fn read(&self, p: &str) -> Option<Vec<u8>> {
            self.files.get(p).map(|(b, _)| b.clone())
        }
        fn age_secs(&self, p: &str) -> Option<i64> {
            self.files.get(p).map(|(_, a)| *a)
        }
        fn is_dir(&self, p: &str) -> bool {
            self.dirs.iter().any(|d| d == p)
        }
    }

    const STABLE: &str = "# comment\n\
(?:^|[\\s/\"'=])long-run\\.sh\\b\ta long run\tten passes each found one fact\n\
(?:^|[\\s/\"'=])jobq-submit\\.sh\\b|inbox/jobq/queue/\ta job resubmitted unchanged\tfour identical reruns\tmode=resubmission\n\
broken(\tbad\tx\n\
onecolumn\n";

    fn unparsed() -> ParsedCommand {
        ParsedCommand {
            status: crate::command::ParseStatus::Parsed,
            commands: Vec::new(),
        }
    }

    fn settings() -> Settings {
        Settings {
            cwd: "/w".into(),
            home: Some("/h".into()),
            record: "/s/sessions/x/probes.md".into(),
            off_file: "/s/OFF".into(),
            ledger: Some("/h/inbox/jobq/failures.tsv".into()),
            done_dir: Some("/h/inbox/jobq/done".into()),
            max_age_secs: MAX_AGE_SECS,
        }
    }

    fn decide(t: &Table, cmd: &str) -> Decision {
        let (stable, _) = Stable::parse(STABLE);
        check(cmd, &unparsed(), &stable, &settings(), t)
    }

    #[test]
    fn stable_parses_modes_and_reports_bad_lines() {
        let (s, errors) = Stable::parse(STABLE);
        assert_eq!(s.lines.len(), 2);
        assert!(!s.lines[0].resubmission);
        assert!(s.lines[1].resubmission);
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(errors[0].starts_with("line 4:"), "{errors:?}");
        assert!(Stable::parse("").0.is_empty());
    }

    #[test]
    fn shell_words_follow_quotes() {
        assert_eq!(
            shell_words(r#"a 'b c' "d \"e\"" f\ g"#),
            vec!["a", "b c", "d \"e\"", "f g"]
        );
        assert_eq!(shell_words("a 'b"), vec!["a", "'b"]);
    }

    #[test]
    fn record_rules() {
        let mut t = Table::default();
        assert!(matches!(
            decide(&t, "bash long-run.sh"),
            Decision::Refuse(_)
        ));
        let good = "RUN: x\nPROBE a :: b -> pass\nPROBE c :: d -> pass\nPROBE e :: f -> pass\n";
        t.files
            .insert("/s/sessions/x/probes.md".into(), (good.into(), 60));
        assert_eq!(
            decide(&t, "bash long-run.sh"),
            Decision::Allow {
                what: "a long run".into()
            }
        );
        t.files.insert(
            "/s/sessions/x/probes.md".into(),
            (good.into(), MAX_AGE_SECS + 60),
        );
        let Decision::Refuse(r) = decide(&t, "bash long-run.sh") else {
            panic!()
        };
        assert!(r.text.contains("46 minutes old (limit 45)"), "{}", r.text);
        assert!(r.text.contains("FOREMAIN_ALLOW=inchworm"), "{}", r.text);
        t.files
            .insert("/s/sessions/x/probes.md".into(), (Vec::new(), 1));
        let Decision::Refuse(r) = decide(&t, "bash long-run.sh") else {
            panic!("an empty record is not a record")
        };
        assert!(r.text.contains("0 passing probe line(s)"), "{}", r.text);
        assert_eq!(decide(&t, "cat long-run.sh"), Decision::NotGated);
        assert_eq!(
            decide(
                &t,
                "INCHWORM_OK=1 INCHWORM_REASON=\"a down service\" bash long-run.sh"
            ),
            Decision::Bypass {
                what: "a long run".into(),
                reason: "a down service".into()
            }
        );
        assert_eq!(
            decide(
                &t,
                "FOREMAIN_ALLOW=destructive-git,inchworm bash long-run.sh"
            ),
            Decision::Bypass {
                what: "a long run".into(),
                reason: "FOREMAIN_ALLOW=inchworm".into()
            }
        );
    }

    #[test]
    fn resubmission_rules() {
        let mut t = Table::default();
        let failed = b"#!/bin/bash\ncargo test\n".to_vec();
        let key = resubmit::job_key(&failed);
        t.files.insert("/w/job.sh".into(), (failed, 0));
        t.files.insert(
            "/w/new.sh".into(),
            (b"#!/bin/bash\ncargo test -- x\n".to_vec(), 0),
        );
        t.files.insert(
            "/h/inbox/jobq/failures.tsv".into(),
            (
                format!("2026-01-02T16:05:00Z\told-1\t{key}\tabc\tfp\t1\tsess\t\tl\n").into_bytes(),
                0,
            ),
        );
        t.files.insert(
            "/h/inbox/jobq/done/old-1/failure-tail".into(),
            (b"test x ... FAILED\n".to_vec(), 0),
        );
        let Decision::Refuse(r) = decide(&t, "jobq-submit.sh old-2 job.sh") else {
            panic!()
        };
        assert!(r.text.contains(&key), "{}", r.text);
        assert!(r.text.contains("old-1 (exit 1)"), "{}", r.text);
        assert!(r.text.contains("  | test x ... FAILED"), "{}", r.text);
        assert_eq!(
            decide(&t, "jobq-submit.sh new-1 new.sh"),
            Decision::NotGated
        );
        // No ledger configured: nothing to compare against.
        let (stable, _) = Stable::parse(STABLE);
        let mut s = settings();
        s.ledger = None;
        assert_eq!(
            check("jobq-submit.sh old-2 job.sh", &unparsed(), &stable, &s, &t),
            Decision::NotGated
        );
        t.files.insert(
            "/s/sessions/x/probes.md".into(),
            (
                b"CHANGED: the dependency fix merged\nPROBE the test :: cargo test x -> pass\n"
                    .to_vec(),
                5,
            ),
        );
        assert!(matches!(
            decide(&t, "jobq-submit.sh old-2 job.sh"),
            Decision::Allow { .. }
        ));
    }
}
