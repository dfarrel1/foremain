//! `foremain canary list|run` (design 44): check the runtime priors catalog
//! against the components it describes. A canary exercises one behaviour in
//! seconds and reports pass, fail or skip; `--write` records the result in a
//! catalog file (a pass verifies the entries it checks, a failure marks them
//! drifted). The claims themselves are never changed by a run.

use foremain_adapters::HarnessExt as _;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command as Proc, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_core::runtime_priors::{self as rp, CANARIES, Catalog, Outcome, Verdict};
use serde_json::Value;

/// The `canary` command tree.
pub fn command() -> Command {
    let catalog = || {
        Arg::new("catalog")
            .long("catalog")
            .value_name("FILE")
            .help("A runtime-priors.v1 catalog file [default: the catalog this release ships]")
    };
    Command::new("canary")
        .about("Check the runtime priors catalog against the agent CLIs, tools and layers it describes (design 44)")
        .subcommand_required(true)
        .subcommand(
            Command::new("list")
                .about("The canaries, and the catalog's entries by state")
                .arg(catalog())
                .arg(
                    Arg::new("entries")
                        .long("entries")
                        .action(ArgAction::SetTrue)
                        .help("List every entry with its state and prior weight"),
                ),
        )
        .subcommand(
            Command::new("run")
                .about("Run canaries: exit 0 when none failed, 1 when one failed, 2 on bad input")
                .arg(
                    Arg::new("names")
                        .num_args(0..)
                        .value_name("CANARY")
                        .help("The canaries to run [default: all]; a2-resume-keeps-id spends two short turns on --model"),
                )
                .arg(catalog())
                .arg(
                    Arg::new("write")
                        .long("write")
                        .action(ArgAction::SetTrue)
                        .requires("catalog")
                        .help("Record each pass and failure in the --catalog file"),
                )
                .arg(
                    Arg::new("agent")
                        .long("agent")
                        .value_name("CMD")
                        .default_value("claude")
                        .help("The agent CLI the active canaries start"),
                )
                .arg(
                    Arg::new("model")
                        .long("model")
                        .value_name("MODEL")
                        .default_value("haiku")
                        .help("The model for canaries that spend a turn"),
                )
                .arg(Arg::new("transcripts").long("transcripts").value_name("DIR").help(
                    "Claude Code transcripts [default: $CLAUDE_CONFIG_DIR/projects, else ~/.claude/projects]",
                ))
                .arg(Arg::new("pools").long("pools").value_name("FILE").help(
                    "Host pools for r7-pool-tools: {\"pools\": [{\"name\", \"hosts\", \"tools\"}]}; a host named local is this machine, others are reached with ssh",
                )),
        )
}

/// Run `foremain canary <verb>`.
pub fn run(m: &ArgMatches, rctx: &crate::repo::Ctx, io: &mut crate::repo::Io<'_>) -> u8 {
    match m.subcommand() {
        Some(("list", lm)) => list(lm, io),
        Some(("run", rm)) => run_canaries(rm, &rctx.vars, io),
        _ => 2,
    }
}

fn load(m: &ArgMatches) -> Result<Catalog, String> {
    match m.get_one::<String>("catalog") {
        Some(p) => fs::read_to_string(p)
            .map_err(|e| format!("{p}: {e}"))
            .and_then(|t| rp::parse(&t).map_err(|e| format!("{p}: {e}"))),
        None => rp::parse(rp::BUNDLED),
    }
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

/// Today's UTC date and its day number.
fn today() -> (String, i64) {
    let now = unix_now();
    (
        foremain_core::time::utc_seconds(now)[..10].to_owned(),
        now.div_euclid(86_400),
    )
}

fn list(m: &ArgMatches, io: &mut crate::repo::Io<'_>) -> u8 {
    let c = match load(m) {
        Ok(c) => c,
        Err(e) => {
            crate::say!(io.err, "foremain canary list: {e}");
            return 2;
        }
    };
    let (date, day) = today();
    crate::say!(io.out, "canaries ({}):", CANARIES.len());
    for k in CANARIES {
        let n = c
            .entries
            .iter()
            .filter(|e| e.canary.as_deref() == Some(k.name))
            .count();
        crate::say!(
            io.out,
            "  {:<26} {:<3} {:<7} {} entr{}: {}",
            k.name,
            k.behaviour,
            k.kind.as_str(),
            n,
            if n == 1 { "y" } else { "ies" },
            k.asserts
        );
    }
    let mut counts = [0usize; 3];
    for e in &c.entries {
        counts[match c.state_on(e, day) {
            rp::State::Current => 0,
            rp::State::Stale => 1,
            rp::State::Drifted => 2,
        }] += 1;
    }
    crate::say!(
        io.out,
        "catalog on {date}: {} entries, {} current, {} stale, {} drifted",
        c.entries.len(),
        counts[0],
        counts[1],
        counts[2]
    );
    if m.get_flag("entries") {
        for e in &c.entries {
            crate::say!(
                io.out,
                "  {:<3} {:<22} {:<7} w={:.2} verified {} by {:?}{}  {}",
                e.id,
                e.component,
                c.state_on(e, day).as_str(),
                Catalog::weight(e, day, true),
                e.verified_at.as_deref().unwrap_or("never"),
                e.verified_by,
                e.canary
                    .as_deref()
                    .map_or_else(String::new, |k| format!(" canary {k}")),
                e.claim
            );
        }
    }
    0
}

/// What the canaries need from the command line.
#[derive(Debug, Clone)]
pub struct Ctx {
    /// The agent CLI.
    pub agent: String,
    /// The model for turns.
    pub model: String,
    /// Claude Code's transcripts directory.
    pub transcripts: Option<PathBuf>,
    /// The pools file.
    pub pools: Option<PathBuf>,
    /// The foremain binary whose contract self canaries check.
    pub foremain: PathBuf,
}

fn run_canaries(
    m: &ArgMatches,
    vars: &foremain_sys::ctx::Vars,
    io: &mut crate::repo::Io<'_>,
) -> u8 {
    let mut c = match load(m) {
        Ok(c) => c,
        Err(e) => {
            crate::say!(io.err, "foremain canary run: {e}");
            return 2;
        }
    };
    let names: Vec<String> = m.get_many::<String>("names").map_or_else(
        || CANARIES.iter().map(|k| k.name.to_owned()).collect(),
        |v| v.cloned().collect(),
    );
    if let Some(bad) = names.iter().find(|n| rp::canary(n).is_none()) {
        let known: Vec<&str> = CANARIES.iter().map(|k| k.name).collect();
        crate::say!(
            io.err,
            "foremain canary run: no canary named {bad}\nfix: one of {}",
            known.join(", ")
        );
        return 2;
    }
    let ctx = Ctx {
        agent: m
            .get_one::<String>("agent")
            .cloned()
            .unwrap_or_else(|| "claude".into()),
        model: m
            .get_one::<String>("model")
            .cloned()
            .unwrap_or_else(|| "haiku".into()),
        transcripts: m
            .get_one::<String>("transcripts")
            .map(PathBuf::from)
            .or_else(|| default_transcripts(vars)),
        pools: m.get_one::<String>("pools").map(PathBuf::from),
        foremain: std::env::current_exe().unwrap_or_else(|_| PathBuf::from("foremain")),
    };
    let (date, _) = today();
    let mut failed = false;
    let mut changed = 0;
    for name in &names {
        let o = run_one(name, &ctx);
        failed |= o.verdict == Verdict::Fail;
        crate::say!(
            io.out,
            "{:<4} {:<26} {}{}",
            o.verdict.as_str(),
            o.canary,
            o.observed,
            o.version
                .as_deref()
                .map_or_else(String::new, |v| format!(" [{v}]"))
        );
        changed += c.apply(&o, &date);
    }
    if m.get_flag("write") {
        let p = m.get_one::<String>("catalog").map_or("", String::as_str);
        if let Err(e) = fs::write(p, c.to_file_text()) {
            crate::say!(io.err, "foremain canary run: {p}: {e}");
            return 2;
        }
        crate::say!(io.out, "wrote {changed} entry change(s) to {p}");
    }
    u8::from(failed)
}

/// Run the canary named `name`.
pub fn run_one(name: &str, ctx: &Ctx) -> Outcome {
    let (verdict, observed, version) = match name {
        "a1-pane-shell-after-exit" => a1(ctx),
        "a2-resume-keeps-id" => a2(ctx),
        "a6-usage-limit-record" => match &ctx.transcripts {
            Some(d) => a6(d),
            None => (Verdict::Skip, "no transcripts directory".into(), None),
        },
        "r4-long-job-held" => r4(&ctx.foremain),
        "r7-pool-tools" => match &ctx.pools {
            Some(p) => r7(p),
            None => (
                Verdict::Skip,
                "no pools file (--pools); pools are deployment configuration".into(),
                None,
            ),
        },
        _ => (Verdict::Skip, "not a canary".into(), None),
    };
    Outcome {
        canary: name.to_owned(),
        verdict,
        observed,
        version,
    }
}

type Check = (Verdict, String, Option<String>);

fn default_transcripts(vars: &foremain_sys::ctx::Vars) -> Option<PathBuf> {
    foremain_adapters::Harness::ClaudeCode
        .config_dir(&|k| vars.get(k).map(str::to_owned))
        .map(|d| d.join("projects"))
}

/// A scratch directory removed on drop.
#[derive(Debug)]
struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Result<Scratch, String> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let p = std::env::temp_dir().join(format!(
            "foremain-canary-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        Ok(Scratch(p))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Run `cmd` with stdin closed, killing it after `limit`.
fn output_within(cmd: &mut Proc, limit: Duration) -> Result<Output, String> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut out = child.stdout.take().expect("piped stdout");
    let mut err = child.stderr.take().expect("piped stderr");
    let o = thread::spawn(move || {
        let mut b = Vec::new();
        let _ = out.read_to_end(&mut b);
        b
    });
    let e = thread::spawn(move || {
        let mut b = Vec::new();
        let _ = err.read_to_end(&mut b);
        b
    });
    let start = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
            break s;
        }
        if start.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("no exit within {}s", limit.as_secs()));
        }
        thread::sleep(Duration::from_millis(50));
    };
    Ok(Output {
        status,
        stdout: o.join().unwrap_or_default(),
        stderr: e.join().unwrap_or_default(),
    })
}

fn first_line(b: &[u8]) -> String {
    String::from_utf8_lossy(b)
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .to_owned()
}

/// The agent CLI's `--version` line, or why it could not run.
fn agent_version(agent: &str) -> Result<String, String> {
    match output_within(Proc::new(agent).arg("--version"), Duration::from_secs(30)) {
        Ok(o) if o.status.success() => Ok(first_line(&o.stdout)),
        Ok(o) => Err(format!("{agent} --version exited {}", o.status)),
        Err(e) => Err(format!("{agent} --version: {e}")),
    }
}

/// A terminal pane the A1 canary drives.
pub trait Pane {
    /// The pane's foreground command, once it has one.
    fn foreground(&self) -> Option<String>;
    /// Type `text` and press Return.
    fn type_line(&self, text: &str) -> Result<(), String>;
    /// Press Ctrl-C.
    fn interrupt(&self) -> Result<(), String>;
}

/// How long the A1 canary waits at each step.
#[derive(Debug, Clone, Copy)]
pub struct Waits {
    /// For the shell, then the agent, to come up.
    pub start: Duration,
    /// For the shell to return after the agent is interrupted.
    pub exit: Duration,
    /// Between polls.
    pub poll: Duration,
}

fn wait_for(
    p: &dyn Pane,
    limit: Duration,
    poll: Duration,
    ok: impl Fn(&str) -> bool,
) -> Option<String> {
    let start = Instant::now();
    let mut last = None;
    loop {
        if let Some(f) = p.foreground() {
            if ok(&f) {
                return Some(f);
            }
            last = Some(f);
        }
        if start.elapsed() >= limit {
            return last.filter(|f| ok(f));
        }
        thread::sleep(poll);
    }
}

/// The pane's foreground command once two reads a poll apart agree: a new
/// pane can report its server's own process before the shell has started.
fn settled(p: &dyn Pane, limit: Duration, poll: Duration) -> Option<String> {
    let start = Instant::now();
    let mut last: Option<String> = None;
    loop {
        let now = p.foreground();
        if now.is_some() && now == last {
            return now;
        }
        if start.elapsed() >= limit {
            return None;
        }
        last = now;
        thread::sleep(poll);
    }
}

/// A1: start `agent` in the pane, interrupt it twice (the agent CLI's own
/// exit), and check that the pane's foreground command is the shell again.
pub fn a1_check(p: &dyn Pane, agent: &str, w: Waits) -> (Verdict, String) {
    let Some(shell) = settled(p, w.start, w.poll) else {
        return (
            Verdict::Skip,
            "the pane reported no foreground command".into(),
        );
    };
    if let Err(e) = p.type_line(agent) {
        return (Verdict::Skip, format!("typing into the pane: {e}"));
    }
    let Some(started) = wait_for(p, w.start, w.poll, |f| f != shell) else {
        return (
            Verdict::Skip,
            format!(
                "{agent} did not take the pane's foreground within {}s",
                w.start.as_secs()
            ),
        );
    };
    for _ in 0..2 {
        if let Err(e) = p.interrupt() {
            return (Verdict::Skip, format!("interrupting: {e}"));
        }
        thread::sleep(w.poll.min(Duration::from_millis(300)));
    }
    match wait_for(p, w.exit, w.poll, |f| f == shell) {
        Some(_) => (
            Verdict::Pass,
            format!("foreground {started}, then {shell} after exit"),
        ),
        None => (
            Verdict::Fail,
            format!(
                "foreground still {} {}s after two interrupts (shell {shell})",
                p.foreground().unwrap_or_else(|| "none".into()),
                w.exit.as_secs()
            ),
        ),
    }
}

/// A pane on a private tmux server, killed on drop.
#[derive(Debug)]
struct TmuxPane {
    socket: String,
}

impl TmuxPane {
    fn tmux(&self) -> Proc {
        let mut c = Proc::new("tmux");
        c.args(["-L", &self.socket, "-f", "/dev/null"]);
        c
    }

    fn start(dir: &Path) -> Result<TmuxPane, String> {
        let p = TmuxPane {
            socket: format!("foremain-canary-{}", std::process::id()),
        };
        let o = p
            .tmux()
            .args([
                "new-session",
                "-d",
                "-s",
                "canary",
                "-x",
                "160",
                "-y",
                "48",
                "-c",
            ])
            .arg(dir)
            .arg("sh")
            .output()
            .map_err(|e| format!("tmux: {e}"))?;
        if o.status.success() {
            Ok(p)
        } else {
            Err(format!("tmux new-session: {}", first_line(&o.stderr)))
        }
    }

    fn keys(&self, args: &[&str]) -> Result<(), String> {
        let o = self
            .tmux()
            .args(["send-keys", "-t", "canary"])
            .args(args)
            .output()
            .map_err(|e| e.to_string())?;
        if o.status.success() {
            Ok(())
        } else {
            Err(first_line(&o.stderr))
        }
    }
}

impl Pane for TmuxPane {
    fn foreground(&self) -> Option<String> {
        let o = self
            .tmux()
            .args([
                "display-message",
                "-p",
                "-t",
                "canary",
                "#{pane_current_command}",
            ])
            .output()
            .ok()?;
        let f = first_line(&o.stdout);
        (o.status.success() && !f.is_empty()).then_some(f)
    }

    fn type_line(&self, text: &str) -> Result<(), String> {
        self.keys(&["-l", text])?;
        self.keys(&["Enter"])
    }

    fn interrupt(&self) -> Result<(), String> {
        self.keys(&["C-c"])
    }
}

impl Drop for TmuxPane {
    fn drop(&mut self) {
        let _ = self.tmux().arg("kill-server").output();
    }
}

fn a1(ctx: &Ctx) -> Check {
    let version = agent_version(&ctx.agent).unwrap_or_else(|_| ctx.agent.clone());
    let dir = match Scratch::new("a1") {
        Ok(d) => d,
        Err(e) => return (Verdict::Skip, e, None),
    };
    let pane = match TmuxPane::start(&dir.0) {
        Ok(p) => p,
        Err(e) => return (Verdict::Skip, e, None),
    };
    let w = Waits {
        start: Duration::from_secs(30),
        exit: Duration::from_secs(15),
        poll: Duration::from_millis(250),
    };
    let (v, o) = a1_check(&pane, &ctx.agent, w);
    let tmux = Proc::new("tmux")
        .arg("-V")
        .output()
        .map_or_else(|_| String::new(), |o| first_line(&o.stdout));
    (v, o, Some(format!("{version}; {tmux}")))
}

/// One headless turn: the session id it reports, or why there is none.
fn turn(ctx: &Ctx, dir: &Path, resume: Option<&str>) -> Result<String, String> {
    let mut cmd = Proc::new(&ctx.agent);
    cmd.current_dir(dir).arg("-p");
    if let Some(id) = resume {
        cmd.args(["--resume", id]);
    }
    cmd.args(["--model", &ctx.model, "--output-format", "json"])
        .arg("Reply with the single word: ok");
    let o = output_within(&mut cmd, Duration::from_secs(180))?;
    let v: Value = serde_json::from_slice(&o.stdout).map_err(|_| {
        format!(
            "exit {}, no JSON result: {}",
            o.status,
            first_line(if o.stdout.is_empty() {
                &o.stderr
            } else {
                &o.stdout
            })
        )
    })?;
    if v.get("is_error").and_then(Value::as_bool) == Some(true) {
        return Err(format!(
            "the turn ended in an error: {}",
            v.get("result").and_then(Value::as_str).unwrap_or("")
        ));
    }
    v.get("session_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "the result carries no session_id".into())
}

fn a2(ctx: &Ctx) -> Check {
    let version = match agent_version(&ctx.agent) {
        Ok(v) => v,
        Err(e) => return (Verdict::Skip, e, None),
    };
    let dir = match Scratch::new("a2") {
        Ok(d) => d,
        Err(e) => return (Verdict::Skip, e, None),
    };
    let first = match turn(ctx, &dir.0, None) {
        Ok(id) => id,
        Err(e) => return (Verdict::Skip, format!("first turn: {e}"), Some(version)),
    };
    match turn(ctx, &dir.0, Some(&first)) {
        Ok(id) if id == first => (
            Verdict::Pass,
            format!("resumed session kept id {first}"),
            Some(version),
        ),
        Ok(id) => (
            Verdict::Fail,
            format!("started as {first}, resumed as {id}"),
            Some(version),
        ),
        Err(e) => (Verdict::Skip, format!("resumed turn: {e}"), Some(version)),
    }
}

/// How many of the newest transcript files A6 reads at most.
const A6_FILES: usize = 2000;

fn jsonl_files(dir: &Path, depth: u8, out: &mut Vec<(SystemTime, PathBuf)>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(md) = e.metadata() else { continue };
        if md.is_dir() && depth > 0 {
            jsonl_files(&p, depth - 1, out);
        } else if md.is_file() && p.extension().is_some_and(|x| x == "jsonl") {
            out.push((md.modified().unwrap_or(UNIX_EPOCH), p));
        }
    }
}

/// A6: the newest usage-limit record in Claude Code's transcripts is
/// machine-readable: `error` `rate_limit`, a numeric `quotaLimits.resetsAt`,
/// and text foremAIn's own limit reader parses.
pub fn a6(dir: &Path) -> Check {
    let mut files = Vec::new();
    jsonl_files(dir, 3, &mut files);
    files.sort_by_key(|f| std::cmp::Reverse(f.0));
    files.truncate(A6_FILES);
    let mut best: Option<(String, Value)> = None;
    for (mtime, p) in &files {
        let secs = mtime
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0));
        let written = foremain_core::time::utc_seconds(secs);
        if best
            .as_ref()
            .is_some_and(|(ts, _)| ts.get(..19) > written.get(..19))
        {
            break;
        }
        let Ok(f) = fs::File::open(p) else { continue };
        for line in BufReader::new(f).lines().map_while(Result::ok) {
            if !line.contains("\"rate_limit\"") {
                continue;
            }
            let Ok(v) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if v.get("isApiErrorMessage").and_then(Value::as_bool) != Some(true)
                || v.get("error").and_then(Value::as_str) != Some("rate_limit")
            {
                continue;
            }
            let ts = v
                .get("timestamp")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            if best.as_ref().is_none_or(|(b, _)| ts > *b) {
                best = Some((ts, v));
            }
        }
    }
    let Some((ts, v)) = best else {
        return (
            Verdict::Skip,
            format!(
                "no usage-limit record in {} transcript file(s)",
                files.len()
            ),
            None,
        );
    };
    let version = v
        .get("version")
        .and_then(Value::as_str)
        .map(|s| format!("Claude Code {s}"));
    let resets = v
        .get("quotaLimits")
        .and_then(|q| q.get("resetsAt"))
        .and_then(Value::as_i64);
    let text: String = v
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(Value::as_array)
        .map_or_else(String::new, |a| {
            a.iter()
                .filter_map(|b| b.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join(" ")
        });
    let notice = crate::sessions::accounts::claude_limit_notice(text.trim())
        .filter(|(_, reset)| !reset.is_empty());
    match (resets, notice) {
        (Some(r), Some((limit, reset))) => (
            Verdict::Pass,
            format!("record of {ts}: {limit} limit, resetsAt {r}, text resets {reset}"),
            version,
        ),
        (r, n) => {
            let mut missing = Vec::new();
            if r.is_none() {
                missing.push("no numeric quotaLimits.resetsAt".to_owned());
            }
            if n.is_none() {
                missing.push(format!("text the limit reader does not parse: {text:?}"));
            }
            (
                Verdict::Fail,
                format!("record of {ts}: {}", missing.join("; ")),
                version,
            )
        }
    }
}

/// R4: the inchworm gate holds a job expected to run three hours whose class
/// failed with no recorded fix, and names the failure. Runs `foremain
/// inchworm check --dry-run` over records written to a scratch root.
pub fn r4(foremain: &Path) -> Check {
    let root = match Scratch::new("r4") {
        Ok(d) => d,
        Err(e) => return (Verdict::Skip, e, None),
    };
    let c0 = "0".repeat(40);
    let c1 = "1".repeat(40);
    let fp = "cafecafecafe";
    let files = [
        (
            "runs.tsv",
            format!(
                "2026-12-01T00:00:00Z\tcanary-long-1\tcanary-long\tk1\t{c0}\t0\t10800\n\
                 2026-12-01T04:00:00Z\tcanary-long-2\tcanary-long\tk2\t{c0}\t1\t10800\n"
            ),
        ),
        (
            "failures.tsv",
            format!("2026-12-01T04:00:00Z\tcanary-long-2\tk2\t{c0}\t{fp}\t1\ts\t\t{fp}\n"),
        ),
        (
            "canary-long-3",
            format!("#!/usr/bin/env bash\ngit -C r checkout {c1}\n./long.sh\n"),
        ),
    ];
    for (name, text) in &files {
        if let Err(e) = fs::write(root.0.join(name), text) {
            return (Verdict::Skip, format!("{name}: {e}"), None);
        }
    }
    let o = output_within(
        Proc::new(foremain)
            .args(["inchworm", "check", "--dry-run", "--commits", &c1, "--root"])
            .arg(&root.0)
            .arg(root.0.join("canary-long-3")),
        Duration::from_secs(60),
    );
    let version = Some(format!("foremain {}", foremain_core::VERSION));
    match o {
        Err(e) => (
            Verdict::Skip,
            format!("foremain inchworm check: {e}"),
            version,
        ),
        Ok(o) => {
            let text = String::from_utf8_lossy(&o.stdout).into_owned();
            let held = o.status.code() == Some(3) && text.contains("held at step");
            if held && text.contains(fp) {
                (Verdict::Pass, first_line(text.as_bytes()), version)
            } else {
                (
                    Verdict::Fail,
                    format!(
                        "exit {}, expected 3 and a hold naming {fp}: {}",
                        o.status,
                        first_line(if text.is_empty() {
                            &o.stderr
                        } else {
                            text.as_bytes()
                        })
                    ),
                    version,
                )
            }
        }
    }
}

fn is_tool_name(t: &str) -> bool {
    !t.is_empty()
        && t.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
}

/// Whether `tool` is on `host`'s PATH: `Some(bool)`, or `None` when the host
/// could not be asked.
fn has_tool(host: &str, tool: &str) -> Option<bool> {
    let mut cmd = if host == "local" {
        let mut c = Proc::new("sh");
        c.args(["-c", "command -v \"$1\"", "sh", tool]);
        c
    } else {
        let mut c = Proc::new("ssh");
        c.args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=10", host])
            .arg(format!("command -v {tool}"));
        c
    };
    let o = output_within(&mut cmd, Duration::from_secs(30)).ok()?;
    match o.status.code() {
        Some(0) => Some(true),
        Some(255) if host != "local" => None,
        Some(_) => Some(false),
        None => None,
    }
}

/// R7: every host of each declared pool has the pool's tools.
pub fn r7(pools: &Path) -> Check {
    let v: Value = match fs::read_to_string(pools)
        .map_err(|e| e.to_string())
        .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))
    {
        Ok(v) => v,
        Err(e) => return (Verdict::Skip, format!("{}: {e}", pools.display()), None),
    };
    let strs = |p: &Value, k: &str| -> Vec<String> {
        p.get(k)
            .and_then(Value::as_array)
            .map_or_else(Vec::new, |a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
    };
    let list = v
        .get("pools")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if list.is_empty() {
        return (
            Verdict::Skip,
            format!("{}: no pools", pools.display()),
            None,
        );
    }
    let (mut checked, mut missing, mut unreachable) = (0, Vec::new(), Vec::new());
    for p in &list {
        let name = p.get("name").and_then(Value::as_str).unwrap_or("?");
        let tools = strs(p, "tools");
        if let Some(bad) = tools.iter().find(|t| !is_tool_name(t)) {
            return (
                Verdict::Skip,
                format!("pool {name}: {bad:?} is not a command name"),
                None,
            );
        }
        for host in strs(p, "hosts") {
            let mut reached = true;
            for t in &tools {
                match has_tool(&host, t) {
                    Some(true) => checked += 1,
                    Some(false) => {
                        checked += 1;
                        missing.push(format!("{name}/{host}: {t}"));
                    }
                    None => {
                        reached = false;
                        break;
                    }
                }
            }
            if !reached {
                unreachable.push(format!("{name}/{host}"));
            }
        }
    }
    let note = if unreachable.is_empty() {
        String::new()
    } else {
        format!("; not reached: {}", unreachable.join(", "))
    };
    if !missing.is_empty() {
        (
            Verdict::Fail,
            format!("missing {}{note}", missing.join(", ")),
            None,
        )
    } else if checked == 0 {
        (Verdict::Skip, format!("no host reached{note}"), None)
    } else {
        (
            Verdict::Pass,
            format!("{checked} tool check(s) present{note}"),
            None,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    /// A pane whose foreground follows a script: the shell until a line is
    /// typed, the agent until `exits_after` interrupts, then `after`.
    struct FakePane {
        fg: RefCell<String>,
        exits_after: u32,
        interrupts: Cell<u32>,
        after: String,
    }

    impl Pane for FakePane {
        fn foreground(&self) -> Option<String> {
            Some(self.fg.borrow().clone())
        }
        fn type_line(&self, _: &str) -> Result<(), String> {
            *self.fg.borrow_mut() = "claude".into();
            Ok(())
        }
        fn interrupt(&self) -> Result<(), String> {
            self.interrupts.set(self.interrupts.get() + 1);
            if self.interrupts.get() >= self.exits_after {
                *self.fg.borrow_mut() = self.after.clone();
            }
            Ok(())
        }
    }

    fn fast() -> Waits {
        Waits {
            start: Duration::from_millis(200),
            exit: Duration::from_millis(200),
            poll: Duration::from_millis(10),
        }
    }

    fn pane(exits_after: u32, after: &str) -> FakePane {
        FakePane {
            fg: RefCell::new("sh".into()),
            exits_after,
            interrupts: Cell::new(0),
            after: after.into(),
        }
    }

    #[test]
    fn a1_passes_when_the_shell_returns_and_fails_on_anything_else() {
        let (v, o) = a1_check(&pane(2, "sh"), "claude", fast());
        assert_eq!(v, Verdict::Pass, "{o}");
        assert!(o.contains("foreground claude, then sh"), "{o}");
        let (v, o) = a1_check(&pane(2, "node"), "claude", fast());
        assert_eq!(v, Verdict::Fail, "{o}");
        assert!(o.contains("foreground still node"), "{o}");
        let (v, _) = a1_check(&pane(9, "sh"), "claude", fast());
        assert_eq!(v, Verdict::Fail);
    }

    #[test]
    fn a1_takes_the_shell_only_once_the_pane_settles() {
        struct Settling<'a>(&'a FakePane, &'a Cell<u32>);
        impl Pane for Settling<'_> {
            fn foreground(&self) -> Option<String> {
                self.1.set(self.1.get() + 1);
                if self.1.get() == 2 {
                    *self.0.fg.borrow_mut() = "sh".into();
                }
                self.0.foreground()
            }
            fn type_line(&self, t: &str) -> Result<(), String> {
                self.0.type_line(t)
            }
            fn interrupt(&self) -> Result<(), String> {
                self.0.interrupt()
            }
        }
        let p = pane(2, "sh");
        *p.fg.borrow_mut() = "tmux".into();
        let reads = Cell::new(0);
        let (v, o) = a1_check(&Settling(&p, &reads), "claude", fast());
        assert_eq!(v, Verdict::Pass, "{o}");
        assert!(o.contains("then sh after exit"), "{o}");
    }

    #[test]
    fn a1_skips_when_the_agent_never_starts() {
        struct Dead;
        impl Pane for Dead {
            fn foreground(&self) -> Option<String> {
                Some("sh".into())
            }
            fn type_line(&self, _: &str) -> Result<(), String> {
                Ok(())
            }
            fn interrupt(&self) -> Result<(), String> {
                Ok(())
            }
        }
        let (v, o) = a1_check(&Dead, "claude", fast());
        assert_eq!(v, Verdict::Skip);
        assert!(o.contains("did not take the pane's foreground"), "{o}");
    }

    fn write(dir: &Path, rel: &str, text: &str) {
        let p = dir.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    const LIMIT: &str = r#"{"type":"assistant","timestamp":"2026-11-19T13:31:06.748Z","isApiErrorMessage":true,"error":"rate_limit","apiErrorStatus":429,"version":"2.1.328","quotaLimits":{"status":"rejected","resetsAt":1795651200,"rateLimitType":"seven_day"},"message":{"model":"<synthetic>","content":[{"type":"text","text":"You've hit your weekly limit · resets Nov 26, 12am (UTC)"}]}}"#;

    #[test]
    fn a6_reads_the_newest_usage_limit_record() {
        let t = tempfile::tempdir().unwrap();
        let old = LIMIT
            .replace("2026-11-19T13:31:06.748Z", "2026-11-01T00:00:00.000Z")
            .replace("1795651200", "\"soon\"");
        write(
            t.path(),
            "p1/a.jsonl",
            &format!("{{\"type\":\"user\"}}\n{old}\n"),
        );
        write(
            t.path(),
            "p2/b/subagents/agent-x.jsonl",
            &format!("{LIMIT}\n"),
        );
        let (v, o, version) = a6(t.path());
        assert_eq!(v, Verdict::Pass, "{o}");
        assert!(o.contains("weekly limit, resetsAt 1795651200"), "{o}");
        assert_eq!(version.as_deref(), Some("Claude Code 2.1.328"));
    }

    #[test]
    fn a6_fails_when_the_newest_record_lost_its_reset_and_skips_with_none() {
        let t = tempfile::tempdir().unwrap();
        let (v, _, _) = a6(t.path());
        assert_eq!(v, Verdict::Skip);
        let drifted = LIMIT.replace("\"resetsAt\":1795651200,", "").replace(
            "You've hit your weekly limit · resets Nov 26, 12am (UTC)",
            "Limit reached",
        );
        write(t.path(), "p/a.jsonl", &format!("{drifted}\n"));
        let (v, o, _) = a6(t.path());
        assert_eq!(v, Verdict::Fail, "{o}");
        assert!(o.contains("no numeric quotaLimits.resetsAt"), "{o}");
        assert!(o.contains("does not parse"), "{o}");
    }

    #[test]
    fn r7_finds_a_missing_tool_on_this_machine() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("pools.json");
        fs::write(
            &p,
            r#"{"pools":[{"name":"build","hosts":["local"],"tools":["sh"]}]}"#,
        )
        .unwrap();
        let (v, o, _) = r7(&p);
        assert_eq!(v, Verdict::Pass, "{o}");
        fs::write(
            &p,
            r#"{"pools":[{"name":"build","hosts":["local"],"tools":["sh","no-such-tool-xyz"]}]}"#,
        )
        .unwrap();
        let (v, o, _) = r7(&p);
        assert_eq!(v, Verdict::Fail, "{o}");
        assert!(o.contains("build/local: no-such-tool-xyz"), "{o}");
        fs::write(
            &p,
            r#"{"pools":[{"name":"build","hosts":["local"],"tools":["sh; rm"]}]}"#,
        )
        .unwrap();
        assert_eq!(r7(&p).0, Verdict::Skip);
    }

    #[test]
    fn output_within_kills_a_command_past_its_limit() {
        let e = output_within(Proc::new("sleep").arg("5"), Duration::from_millis(200)).unwrap_err();
        assert!(e.contains("no exit within"), "{e}");
    }
}
