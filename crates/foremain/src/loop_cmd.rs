//! `foremain loop` (design 15.3): the keep/discard loop. A person writes the
//! program file; `run` scores each iteration's change against the best so
//! far, commits it if it is better and restores the work tree if not. The
//! rules for program files, scores and scope are in
//! [`foremain_core::loops`].
//!
//! The loop runs only in a linked worktree, so a restore never touches a
//! shared checkout, and only from a clean tree, so a restore never throws
//! away work that was there before the loop.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_core::loops::{self, Outcome, Program, Row, Runner};
use foremain_sys::proc::{Cmd, Outcome as Proc};

use crate::hook::facts;

fn name_arg() -> Arg {
    Arg::new("name")
        .required(true)
        .value_name("NAME")
        .help("The loop: its program file is .foremain/loops/<NAME>.md")
}

/// The `loop` command group.
pub fn command() -> Command {
    Command::new("loop")
        .about("The keep/discard loop (design 15.3)")
        .subcommand_required(true)
        .subcommand(
            Command::new("new")
                .about("Write a program file to fill in: .foremain/loops/<NAME>.md")
                .arg(name_arg()),
        )
        .subcommand(
            Command::new("run")
                .about("Score iterations: keep a change that beats the best, restore the rest")
                .arg(name_arg())
                .arg(
                    Arg::new("idea")
                        .long("idea")
                        .value_name("TEXT")
                        .help("What this iteration tried (interactive runner)"),
                )
                .arg(
                    Arg::new("program")
                        .long("program")
                        .value_name("PATH")
                        .help("Run this program instead of `codex` or `claude`"),
                )
                .arg(
                    Arg::new("dry-run")
                        .long("dry-run")
                        .action(ArgAction::SetTrue)
                        .help("Print the runner's command as a JSON array and run nothing"),
                ),
        )
        .subcommand(
            Command::new("status")
                .about(
                    "The results so far, the best score, the iterations left and whether it runs",
                )
                .arg(name_arg())
                .arg(crate::output::json_flag().help("Print the loop as loop.v1 JSON")),
        )
        .subcommand(
            Command::new("stop")
                .about("End a running loop after its current iteration")
                .arg(name_arg()),
        )
        .subcommand(
            Command::new("finish")
                .about("Print the results and the kept commits, which are this worktree's branch")
                .arg(name_arg()),
        )
}

fn refuse(err: &mut dyn std::io::Write, verb: &str, what: &str, why: &str, fix: &str) -> u8 {
    let r =
        foremain_core::refusal::Refusal::new(foremain_core::refusal::Code::Other, what, why, fix);
    crate::say!(err, "{}", r.render(&format!("loop {verb}")));
    r.exit().code()
}

struct Paths {
    top: PathBuf,
    program: PathBuf,
    results: PathBuf,
    stop: PathBuf,
    lock: PathBuf,
    started: PathBuf,
    /// The same, relative to `top`.
    rel: loops::Files,
}

fn paths(top: &Path, name: &str) -> Paths {
    let rel = loops::files(name);
    Paths {
        top: top.to_path_buf(),
        program: top.join(&rel.program),
        results: top.join(&rel.results),
        stop: top.join(&rel.stop),
        lock: top.join(&rel.lock),
        started: top.join(&rel.started),
        rel,
    }
}

fn alive(pid: u32) -> bool {
    crate::tools::procs_pid_alive(i64::from(pid))
}

/// Run `foremain loop <verb>`.
pub fn run(m: &ArgMatches, sys: &crate::repo::Ctx, io: &mut crate::repo::Io<'_>) -> u8 {
    let Some((verb, vm)) = m.subcommand() else {
        return 2;
    };
    let name = vm.get_one::<String>("name").map_or("", String::as_str);
    if !loops::valid_name(name) {
        return refuse(
            io.err,
            verb,
            &format!("`{name}` is not a loop name"),
            "the name becomes a file name under .foremain/loops/",
            "use letters, digits, - and _ only",
        );
    }
    let Some(tree) = facts::tree_of(&sys.cwd) else {
        return refuse(
            io.err,
            verb,
            "this directory is not in a git work tree",
            "a loop commits and restores files with git",
            "cd into the loop's worktree",
        );
    };
    let p = paths(&tree.toplevel, name);
    match verb {
        "new" => new(&p, name, io),
        "stop" => match std::fs::write(&p.stop, b"") {
            Ok(()) => {
                crate::say!(io.out, "loop {name}: stopping after the current iteration");
                0
            }
            Err(e) => refuse(
                io.err,
                verb,
                &format!("could not write {}: {e}", p.stop.display()),
                "a running loop checks for that file before each iteration",
                "check the directory exists and is writable",
            ),
        },
        _ => {
            let text = match std::fs::read_to_string(&p.started)
                .or_else(|_| std::fs::read_to_string(&p.program))
            {
                Ok(t) => t,
                Err(e) => {
                    return refuse(
                        io.err,
                        verb,
                        &format!("cannot read {}: {e}", p.rel.program),
                        "the program file holds the loop's scope, metric and caps",
                        &format!("write it first: foremain loop new {name}"),
                    );
                }
            };
            let program = match loops::parse(&text) {
                Ok(pr) => pr,
                Err(bad) => {
                    return refuse(
                        io.err,
                        verb,
                        &format!(
                            "{} is not a valid program:\n  {}",
                            p.rel.program,
                            bad.join("\n  ")
                        ),
                        "a loop runs unattended only within the scope, metric and caps the person set",
                        &format!("correct {} and run again", p.rel.program),
                    );
                }
            };
            let rows = loops::rows(&std::fs::read_to_string(&p.results).unwrap_or_default());
            match verb {
                "status" => status(&p, &program, name, rows, vm.get_flag("json"), io),
                "finish" => finish(&p, name, &rows, io),
                _ => {
                    if tree.toplevel == tree.main {
                        return refuse(
                            io.err,
                            verb,
                            "this is the repository's main checkout",
                            "the loop restores files after every iteration; it runs in its own worktree so a restore never touches shared work",
                            &format!(
                                "foremain track start {name} (or git worktree add), then run the loop there"
                            ),
                        );
                    }
                    Run {
                        p,
                        program,
                        text,
                        name: name.to_owned(),
                        rows,
                    }
                    .go(vm, io)
                }
            }
        }
    }
}

fn new(p: &Paths, name: &str, io: &mut crate::repo::Io<'_>) -> u8 {
    if p.program.exists() {
        return refuse(
            io.err,
            "new",
            &format!("{} already exists", p.rel.program),
            "a program file is the person's; the loop never overwrites it",
            "edit it, or pick another name",
        );
    }
    let written = p
        .program
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&p.program, loops::template()));
    match written {
        Ok(()) => {
            crate::say!(
                io.out,
                "wrote {}: set editable, metric, direction, guard and the caps, then run foremain loop run {name} in the loop's own worktree",
                p.rel.program
            );
            0
        }
        Err(e) => refuse(
            io.err,
            "new",
            &format!("could not write {}: {e}", p.rel.program),
            "the program file lives in the work tree",
            "check the directory is writable",
        ),
    }
}

fn table(rows: &[Row]) -> String {
    let mut s = format!("{}\n", loops::HEADER);
    for r in rows {
        s.push_str(&r.line());
        s.push('\n');
    }
    s
}

fn status(
    p: &Paths,
    program: &Program,
    name: &str,
    rows: Vec<Row>,
    json: bool,
    io: &mut crate::repo::Io<'_>,
) -> u8 {
    let read = |path: &Path| std::fs::read_to_string(path).ok();
    let state = loops::state(read(&p.lock).as_deref(), p.stop.exists(), alive);
    let v = loops::view(name, program, rows, state);
    if json {
        match serde_json::to_string_pretty(&v) {
            Ok(t) => crate::say!(io.out, "{t}"),
            Err(e) => {
                return refuse(
                    io.err,
                    "status",
                    &e.to_string(),
                    "loop.v1 failed to serialize",
                    "report this as a bug",
                );
            }
        }
        return 0;
    }
    print!("{}", table(&v.rows));
    let best = v
        .best
        .map_or_else(|| "none yet".to_owned(), |b| b.to_string());
    let cap = v
        .max_iterations
        .map_or_else(|| "no cap".to_owned(), |n| n.to_string());
    let since = |at: Option<u64>| {
        foremain_core::time::utc_seconds(at.and_then(|t| i64::try_from(t).ok()).unwrap_or(0))
    };
    let state = match (v.state, v.pid) {
        (loops::State::Running, Some(pid)) => {
            format!("running (pid {pid}, since {})", since(v.started_unix))
        }
        (loops::State::Stopping, Some(pid)) => format!(
            "stopping after this iteration (pid {pid}, since {})",
            since(v.started_unix)
        ),
        _ => "not running".to_owned(),
    };
    crate::say!(
        io.out,
        "loop {name}: {state}; best {best}; iterations {} of {cap}; runner {}",
        v.iterations,
        v.runner
    );
    0
}

fn finish(p: &Paths, name: &str, rows: &[Row], io: &mut crate::repo::Io<'_>) -> u8 {
    print!("{}", table(rows));
    let Some(base) = rows.iter().find(|r| r.outcome == Outcome::Baseline) else {
        return refuse(
            io.err,
            "finish",
            "no baseline row",
            "the kept commits are the ones after the baseline's commit",
            &format!("run foremain loop run {name} first"),
        );
    };
    let branch = git(&p.top, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default();
    let log = git(
        &p.top,
        &["log", "--oneline", &format!("{}..HEAD", base.commit)],
    )
    .unwrap_or_default();
    crate::say!(
        io.out,
        "\nkept commits on {} (from {}):\n{}",
        branch.trim(),
        base.commit,
        if log.trim().is_empty() {
            "  none"
        } else {
            log.trim_end()
        }
    );
    crate::say!(
        io.out,
        "\nThe branch is the loop's result. Open a pull request from it when you have read the table; the loop does not open one or merge."
    );
    0
}

fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    match foremain_git::git(args, Some(dir), Duration::from_secs(60)) {
        Proc::Success(o) => Ok(o.stdout),
        Proc::Failed(o) => Err(o.stderr.trim().to_owned()),
        Proc::TimedOut(_) => Err(format!("git {} timed out", args.join(" "))),
        Proc::NotFound => Err("git was not found".to_owned()),
        Proc::Error(e) => Err(e.to_string()),
    }
}

/// Result of a guard or metric command.
enum Ran {
    Pass(String),
    Fail(String),
}

fn sh(cmd: &str, dir: &Path, secs: u64) -> Ran {
    match Cmd::new("sh")
        .args(["-c", cmd])
        .dir(Some(dir))
        .timeout(Duration::from_secs(secs))
        .own_timeout()
        .run()
    {
        Proc::Success(o) => Ran::Pass(o.stdout),
        Proc::Failed(o) => Ran::Fail(format!(
            "exited {:?}: {}",
            o.code,
            o.stderr.lines().last().unwrap_or("").trim()
        )),
        Proc::TimedOut(_) => Ran::Fail(format!("ran past the timebox of {secs}s")),
        Proc::NotFound => Ran::Fail("sh was not found".to_owned()),
        Proc::Error(e) => Ran::Fail(e.to_string()),
    }
}

struct Run {
    p: Paths,
    program: Program,
    text: String,
    name: String,
    rows: Vec<Row>,
}

impl Run {
    /// Paths changed against HEAD, tracked or not, outside `.foremain/loops/`
    /// (the program file is checked against its text at the start instead).
    fn changed(&self) -> Result<Vec<String>, String> {
        let out = git(
            &self.p.top,
            &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
        )?;
        let mut paths = Vec::new();
        let mut parts = out.split('\0').filter(|s| !s.is_empty());
        while let Some(entry) = parts.next() {
            let (xy, path) = entry.split_at(entry.len().min(3));
            if (xy.starts_with('R') || xy.starts_with('C'))
                && let Some(from) = parts.next()
            {
                paths.push(from.to_owned());
            }
            paths.push(path.to_owned());
        }
        let dir = format!("{}/", loops::DIR);
        paths.retain(|x| !x.starts_with(&dir));
        Ok(paths)
    }

    fn program_changed(&self) -> bool {
        std::fs::read_to_string(&self.p.program).ok().as_deref() != Some(self.text.as_str())
    }

    /// Put every changed path outside `.foremain/loops/` back to HEAD, and
    /// the program file back to its text at the baseline. Paths are named
    /// one by one (`git restore --source=HEAD -- <path>`, and removal of
    /// files HEAD does not have), never the whole tree, so the restore
    /// passes the destructive-git guard and the `git` shim.
    fn restore(&self) -> Result<(), String> {
        let changed = self.changed()?;
        if !changed.is_empty() {
            let mut args = vec!["ls-tree", "-r", "-z", "--name-only", "HEAD", "--"];
            args.extend(changed.iter().map(String::as_str));
            let listed = git(&self.p.top, &args)?;
            let in_head: Vec<&str> = listed.split('\0').filter(|x| !x.is_empty()).collect();
            let (tracked, new): (Vec<&String>, Vec<&String>) =
                changed.iter().partition(|c| in_head.contains(&c.as_str()));
            if !tracked.is_empty() {
                let mut args = vec!["restore", "--source=HEAD", "--staged", "--worktree", "--"];
                args.extend(tracked.iter().map(|t| t.as_str()));
                git(&self.p.top, &args)?;
            }
            if !new.is_empty() {
                let mut args = vec!["rm", "-q", "--cached", "--ignore-unmatch", "--"];
                args.extend(new.iter().map(|t| t.as_str()));
                git(&self.p.top, &args)?;
                for n in new {
                    let path = self.p.top.join(n);
                    std::fs::remove_file(&path).map_err(|e| format!("{n}: {e}"))?;
                    let mut dir = path.parent();
                    while let Some(d) = dir.filter(|d| *d != self.p.top) {
                        if std::fs::remove_dir(d).is_err() {
                            break;
                        }
                        dir = d.parent();
                    }
                }
            }
        }
        if self.program_changed() {
            std::fs::write(&self.p.program, &self.text).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn head(&self) -> String {
        git(&self.p.top, &["rev-parse", "--short", "HEAD"])
            .map_or_else(|_| String::new(), |s| s.trim().to_owned())
    }

    fn append(&mut self, row: Row) -> Result<(), String> {
        let mut text = std::fs::read_to_string(&self.p.results).unwrap_or_default();
        if text.is_empty() {
            text = format!("{}\n", loops::HEADER);
        }
        text.push_str(&row.line());
        text.push('\n');
        std::fs::write(&self.p.results, text)
            .map_err(|e| format!("{}: {e}", self.p.rel.results))?;
        self.rows.push(row);
        Ok(())
    }

    fn cap_reached(&self, started: Instant) -> Option<String> {
        if let Some(n) = self.program.max_iterations
            && loops::used(&self.rows) >= n
        {
            return Some(format!("max_iterations ({n}) reached"));
        }
        if let Some(m) = self.program.max_minutes
            && started.elapsed() >= Duration::from_secs(m * 60)
        {
            return Some(format!("max_minutes ({m}) reached"));
        }
        None
    }

    fn go(mut self, m: &ArgMatches, io: &mut crate::repo::Io<'_>) -> u8 {
        let started = Instant::now();
        let fail = |err: &mut dyn std::io::Write, what: &str, why: &str, fix: &str| {
            refuse(err, "run", what, why, fix)
        };
        let headless = matches!(self.program.runner, Runner::Headless(_));
        if headless && m.get_flag("dry-run") {
            let argv = match self.headless_argv(m, io.err) {
                Ok(a) => a,
                Err(code) => return code,
            };
            crate::say!(io.out, "{}", serde_json::Value::from(argv));
            return 0;
        }
        let _lock = match Lock::take(&self.p.lock, &self.name) {
            Ok(l) => l,
            Err((what, fix)) => {
                return fail(
                    io.err,
                    &what,
                    "one loop runs at a time in a worktree; two would restore each other's changes",
                    &fix,
                );
            }
        };
        if self.rows.is_empty() {
            if let Err(e) = self.baseline(io) {
                return fail(io.err, &e.0, &e.1, &e.2);
            }
            if !headless {
                return 0;
            }
        }
        if !headless {
            let idea = m.get_one::<String>("idea").cloned().unwrap_or_default();
            if let Some(why) = self.cap_reached(started) {
                return fail(
                    io.err,
                    &why,
                    "the person set the cap in the program file",
                    &format!(
                        "read foremain loop finish {}; raise the cap only if the person agrees",
                        self.name
                    ),
                );
            }
            return match self.score(&idea) {
                Ok(line) => {
                    crate::say!(io.out, "{line}");
                    0
                }
                Err(e) => fail(
                    io.err,
                    &e,
                    "the iteration could not be scored or restored",
                    "run git status in the loop's worktree and fix what it reports",
                ),
            };
        }
        let _ = std::fs::remove_file(&self.p.stop);
        loop {
            if let Some(why) = self.cap_reached(started) {
                crate::say!(
                    io.out,
                    "loop {}: {why}; best {}",
                    self.name,
                    best_text(&self.rows)
                );
                return 0;
            }
            if self.p.stop.exists() {
                let _ = std::fs::remove_file(&self.p.stop);
                crate::say!(
                    io.out,
                    "loop {}: stopped; best {}",
                    self.name,
                    best_text(&self.rows)
                );
                return 0;
            }
            let argv = match self.headless_argv(m, io.err) {
                Ok(a) => a,
                Err(code) => return code,
            };
            let answer = match self.turn(&argv, io) {
                Ok(a) => a,
                Err(code) => return code,
            };
            match self.score(&idea(&answer)) {
                Ok(line) => crate::say!(io.out, "{line}"),
                Err(e) => {
                    return fail(
                        io.err,
                        &e,
                        "the iteration could not be scored or restored",
                        "run git status in the loop's worktree and fix what it reports",
                    );
                }
            }
        }
    }

    /// One headless turn. A turn that fails restores the tree, records the
    /// row and stops the loop: a runner that fails once (signed out, not
    /// installed, past its timebox) fails the same way next time.
    fn turn(&mut self, argv: &[String], io: &mut crate::repo::Io<'_>) -> Result<String, u8> {
        let why = match Cmd::new(&argv[0])
            .args(&argv[1..])
            .dir(Some(&self.p.top))
            .timeout(Duration::from_secs(self.program.timebox_secs))
            .own_timeout()
            .run()
        {
            Proc::Success(o) => return Ok(o.stdout),
            Proc::Failed(o) => format!("exited {:?}: {}", o.code, o.stderr.trim()),
            Proc::TimedOut(_) => format!("ran past the timebox of {}s", self.program.timebox_secs),
            Proc::NotFound => format!("{} was not found", argv[0]),
            Proc::Error(e) => e.to_string(),
        };
        let mut fix =
            "fix the runner (sign in, install it, or raise the timebox), then run the loop again"
                .to_owned();
        if let Err(e) = self.restore() {
            fix = format!("the restore also failed ({e}); run git status in the worktree");
        }
        let row = Row {
            iteration: loops::used(&self.rows) + 1,
            runner: self.program.runner.name().to_owned(),
            score: None,
            outcome: Outcome::Reverted,
            commit: String::new(),
            idea: format!("runner failed: {}", why.lines().next().unwrap_or("")),
        };
        if let Err(e) = self.append(row) {
            fix = format!("{fix}; the row was not recorded ({e})");
        }
        Err(refuse(
            io.err,
            "run",
            &format!("the runner {why}"),
            "a runner that fails once will fail again; the loop stops rather than spend the budget",
            &fix,
        ))
    }

    /// [`Run::argv`] with `--program` applied, or the refusal's exit code
    /// when foremAIn does not start the runner headless.
    fn headless_argv(
        &self,
        m: &ArgMatches,
        err: &mut dyn std::io::Write,
    ) -> Result<Vec<String>, u8> {
        let runner = self.program.runner.name();
        self.argv(m.get_one::<String>("program").map(String::as_str))
            .ok_or_else(|| {
                refuse(
                    err,
                    "run",
                    &format!("foremain does not start {runner} headless"),
                    "a headless runner is a harness foremain can start",
                    "set runner to codex or claude-code in the program file",
                )
            })
    }

    /// The headless runner's command line, from its harness's spec; `None`
    /// where foremAIn does not start the harness.
    fn argv(&self, program: Option<&str>) -> Option<Vec<String>> {
        let launch = foremain_adapters::Harness::parse(self.program.runner.name())
            .and_then(|h| foremain_adapters::spec(h).launch)?;
        let prompt = prompt(&self.program, &self.name, &self.rows);
        Some((launch.loop_turn)(&foremain_adapters::LoopTurn {
            program,
            dir: &self.p.top,
            max_budget_usd: self.program.max_budget_usd.unwrap_or(0.0),
            max_turns: self.program.max_turns.unwrap_or(0),
            prompt: &prompt,
        }))
    }

    fn baseline(&mut self, io: &mut crate::repo::Io<'_>) -> Result<(), (String, String, String)> {
        let changed = self.changed().map_err(|e| {
            (
                e,
                "git status failed".to_owned(),
                "run git status in the worktree".to_owned(),
            )
        })?;
        if !changed.is_empty() {
            return Err((
                format!("the work tree has changes before the baseline: {}", changed.join(", ")),
                "the baseline is the score of the starting commit, and every iteration restores to it".to_owned(),
                "commit or stash them, then run the loop again".to_owned(),
            ));
        }
        let secs = self.program.timebox_secs;
        if let Ran::Fail(why) = sh(&self.program.guard, &self.p.top, secs) {
            return Err((
                format!("the guard fails before any change: {why}"),
                "an iteration is kept only while the guard passes; a guard that fails already would revert every change".to_owned(),
                format!("fix the code or the guard in {}, then run again", self.p.rel.program),
            ));
        }
        let score = match sh(&self.program.metric, &self.p.top, secs) {
            Ran::Pass(out) => loops::score(&out),
            Ran::Fail(why) => {
                return Err((
                    format!("the metric fails at the starting commit: {why}"),
                    "the loop compares every change with the starting score".to_owned(),
                    format!("fix the metric in {}", self.p.rel.program),
                ));
            }
        };
        let Some(score) = score else {
            return Err((
                "the metric printed no number on its last line".to_owned(),
                "the score is the last number on the metric's last line".to_owned(),
                format!(
                    "make the metric in {} end with the number",
                    self.p.rel.program
                ),
            ));
        };
        let commit = self.head();
        std::fs::write(&self.p.started, &self.text).map_err(|e| {
            (
                format!("could not write {}: {e}", self.p.started.display()),
                "the loop keeps the program as it was at the baseline".to_owned(),
                "check .foremain/loops is writable".to_owned(),
            )
        })?;
        self.append(Row {
            iteration: 0,
            runner: self.program.runner.name().to_owned(),
            score: Some(score),
            outcome: Outcome::Baseline,
            commit,
            idea: "starting commit".to_owned(),
        })
        .map_err(|e| {
            (
                e,
                "the results file is the loop's record".to_owned(),
                "check .foremain/loops is writable".to_owned(),
            )
        })?;
        crate::say!(io.out, "loop {}: baseline {score}", self.name);
        Ok(())
    }

    /// Score the change in the work tree: keep it, restore it, or restore
    /// it as a violation. Returns the line to print.
    fn score(&mut self, idea: &str) -> Result<String, String> {
        let iteration = loops::used(&self.rows) + 1;
        let runner = self.program.runner.name().to_owned();
        let mut row = Row {
            iteration,
            runner,
            score: None,
            outcome: Outcome::Reverted,
            commit: String::new(),
            idea: idea.to_owned(),
        };
        let changed = self.changed()?;
        let mut outside: Vec<String> = changed
            .iter()
            .filter(|c| !loops::in_scope(c, &self.program.editable))
            .cloned()
            .collect();
        if self.program_changed() {
            outside.push(self.p.rel.program.clone());
        }
        let note;
        if !outside.is_empty() {
            self.restore()?;
            row.outcome = Outcome::Violation;
            note = format!(
                "violation: changed outside editable: {}",
                outside.join(", ")
            );
        } else if changed.is_empty() {
            note = "reverted: nothing changed".to_owned();
        } else {
            let secs = self.program.timebox_secs;
            let best = loops::best(&self.rows);
            match sh(&self.program.guard, &self.p.top, secs) {
                Ran::Fail(why) => {
                    self.restore()?;
                    note = format!("reverted: guard failed ({why})");
                }
                Ran::Pass(_) => match sh(&self.program.metric, &self.p.top, secs) {
                    Ran::Fail(why) => {
                        self.restore()?;
                        note = format!("reverted: metric failed ({why})");
                    }
                    Ran::Pass(out) => {
                        row.score = loops::score(&out);
                        match (row.score, best) {
                            (Some(s), Some(b)) if loops::better(self.program.direction, s, b) => {
                                let msg = if idea.is_empty() {
                                    format!("loop {}: {s} (best was {b})", self.name)
                                } else {
                                    format!("loop {}: {s} (best was {b}): {idea}", self.name)
                                };
                                let mut add = vec!["add", "-A", "--"];
                                add.extend(changed.iter().map(String::as_str));
                                git(&self.p.top, &add)?;
                                git(&self.p.top, &["commit", "-q", "-m", &msg])?;
                                row.outcome = Outcome::Kept;
                                row.commit = self.head();
                                note = format!("kept {s} (best was {b}) as {}", row.commit);
                            }
                            (Some(s), Some(b)) => {
                                self.restore()?;
                                note = format!("reverted: {s} is no better than {b}");
                            }
                            _ => {
                                self.restore()?;
                                note = "reverted: the metric printed no number on its last line"
                                    .to_owned();
                            }
                        }
                    }
                },
            }
        }
        self.append(row)?;
        Ok(format!("loop {} iteration {iteration}: {note}", self.name))
    }
}

/// `<name>.lock` while `foremain loop run` runs: this process's pid and
/// start time. Removed when the run ends, however it ends.
struct Lock(PathBuf);

impl Lock {
    /// Create the lock with `create_new`, so two runs cannot both hold it.
    /// A lock whose pid is alive refuses; one whose pid is gone (a run that
    /// was killed) is replaced.
    fn take(path: &Path, name: &str) -> Result<Lock, (String, String)> {
        let now = foremain_sys::clock::since_epoch().as_secs();
        let line = loops::lock_line(std::process::id(), now);
        let cannot = |e: std::io::Error| {
            (
                format!("could not create {}: {e}", path.display()),
                "check .foremain/loops is writable".to_owned(),
            )
        };
        for _ in 0..2 {
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
            {
                Ok(mut f) => {
                    use std::io::Write as _;
                    f.write_all(line.as_bytes()).map_err(cannot)?;
                    return Ok(Lock(path.to_path_buf()));
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let held = std::fs::read_to_string(path).ok();
                    if let (_, Some((pid, at))) = loops::state(held.as_deref(), false, alive) {
                        return Err((
                            format!(
                                "the loop is already running (pid {pid}, since {})",
                                foremain_core::time::utc_seconds(i64::try_from(at).unwrap_or(0))
                            ),
                            format!(
                                "wait for it to finish, or end it with foremain loop stop {name}"
                            ),
                        ));
                    }
                    // The holder is gone: replace its lock.
                    match std::fs::remove_file(path) {
                        Ok(()) => {}
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                        Err(e) => return Err(cannot(e)),
                    }
                }
                Err(e) => return Err(cannot(e)),
            }
        }
        Err((
            format!("{} keeps reappearing", path.display()),
            "another run is starting at the same moment".to_owned(),
        ))
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        // Already gone is the same outcome.
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The idea an iteration tried: the runner's last `idea:` line, else its
/// first non-empty line, cut to 120 characters.
fn idea(answer: &str) -> String {
    let line = answer
        .lines()
        .rev()
        .find_map(|l| l.trim().strip_prefix("idea:"))
        .or_else(|| answer.lines().find(|l| !l.trim().is_empty()))
        .unwrap_or("")
        .trim();
    line.chars().take(120).collect()
}

/// The prompt for one headless iteration.
fn prompt(p: &Program, name: &str, rows: &[Row]) -> String {
    let dir = match p.direction {
        loops::Direction::Higher => "higher is better",
        loops::Direction::Lower => "lower is better",
    };
    let best = loops::best(rows).map_or_else(|| "none yet".to_owned(), |b| b.to_string());
    let mut s = format!(
        "You are one iteration of the keep/discard loop `{name}`.\n\n## Goal\n\n{}\n\n\
         ## Rules\n\n\
         - Make one change, in these paths only: {}. A change anywhere else, or to {}/{name}.md, reverts the whole iteration.\n\
         - Do not commit. After you stop, the loop runs the guard `{}` and then the metric `{}` ({dir}); a score better than the best so far ({best}) is committed, anything else is reverted.\n\
         - You may run the guard and the metric yourself to check your change.\n\
         - End your answer with one line `idea: <what you tried, in a sentence>`.\n",
        p.goal,
        p.editable.join(", "),
        loops::DIR,
        p.guard,
        p.metric,
    );
    let recent: Vec<&Row> = rows.iter().rev().take(10).collect();
    if !recent.is_empty() {
        s.push_str("\n## Recent iterations (newest first)\n\n");
        s.push_str(loops::HEADER);
        s.push('\n');
        for r in recent {
            s.push_str(&r.line());
            s.push('\n');
        }
    }
    s
}

fn best_text(rows: &[Row]) -> String {
    loops::best(rows).map_or_else(|| "none".to_owned(), |b| b.to_string())
}

#[cfg(test)]
mod tests {
    use super::idea;

    #[test]
    fn idea_prefers_the_idea_line() {
        assert_eq!(
            idea("I changed x.\nidea: inline the hot loop\n"),
            "inline the hot loop"
        );
        assert_eq!(
            idea("\nUnrolled the loop.\nMore text"),
            "Unrolled the loop."
        );
    }
}
