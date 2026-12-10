//! `foremain review`: the read-only review of this change (design 15.2, in
//! [`diff`]) and `foremain review inchworm`, the daily inchworm doctrine
//! review (design 15.10).
//!
//! Inchworm is a doctrine, not a rule set: only judgment can tell a long run
//! that was the effect from one run to learn one fact. So the review is a
//! model run with judgment over the day's records, once a day. The command
//! collects the records into a bundle (the deterministic input, never the
//! review), picks the account with the most room, runs the
//! `inchworm-review` skill headless under a turn and a time cap, checks that
//! the page and its Markdown were written, and posts the page's path on the
//! bus. The keeper starts it daily when `review.inchworm.at` is set.

pub mod collect;
pub mod diff;

use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_core::capacity::{self, Policy, Room};
use foremain_sys::proc::Outcome;
use serde::Deserialize;

use crate::sessions::ctx::Ctx;
use collect::{Source, Window};

/// `review.inchworm` in `${XDG_CONFIG_HOME}/foremain/config.yaml`, or the
/// whole of a `--config` file.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Where the page, its Markdown, the bundle and the run log go
    /// [default: `${XDG_STATE_HOME}/foremain/review/inchworm`].
    pub out_dir: Option<String>,
    /// The window in hours [default 24].
    pub hours: Option<f64>,
    /// `claude-code` (default) or `codex`.
    pub harness: Option<String>,
    /// The bus the review reads and posts to [default: `sessions.bus`].
    pub bus: Option<String>,
    /// Who the ready line goes to: `session:<id>`, `track:<name>`, ...
    pub notify_to: Option<String>,
    /// An account at or above this percent is not used [default 90].
    pub ceiling_pct: Option<f64>,
    /// The model run's turn cap [default 80].
    pub max_turns: Option<u32>,
    /// The model run's wall-clock cap in minutes [default 50].
    pub timeout_min: Option<u64>,
    /// Where the model run starts [default: the output folder].
    pub workdir: Option<String>,
    /// `HH:MM` UTC: the keeper starts the review once a day at or after it.
    /// Unset: the keeper does not start it.
    pub at: Option<String>,
    /// The sources of the bundle [default: [`collect::default_sources`]].
    pub sources: Vec<Source>,
}

/// The `review` command: `foremain review --harness <h>` reviews this
/// change; `foremain review inchworm` runs the daily doctrine review.
pub fn command() -> Command {
    diff::command()
        .about("Read-only review of this change in a fresh headless turn (design 15.2); `review inchworm`: the daily doctrine review (design 15.10)")
        .args_conflicts_with_subcommands(true)
        .subcommand_negates_reqs(true)
        .subcommand(
            Command::new("inchworm")
                .about("The daily inchworm doctrine review: collect the day's records, run a model with the inchworm-review skill, write the page, post its path on the bus")
                .arg(Arg::new("config").long("config").value_name("FILE").help("A JSON or YAML file holding the review's config [default: review.inchworm in the foremain config]"))
                .arg(Arg::new("hours").long("hours").value_name("N").value_parser(clap::value_parser!(f64)).help("Window in hours [default: hours in the config, then 24]"))
                .arg(Arg::new("out-dir").long("out-dir").value_name("DIR").help("Output folder [default: out_dir in the config]"))
                .arg(Arg::new("dry-run").long("dry-run").action(ArgAction::SetTrue).help("Collect the bundle, pick the account and print the prompt; no model run, no bus post")),
        )
}

/// Read the config: `explicit` (JSON when it ends in `.json`, else YAML;
/// either the block itself or a whole foremain config), else
/// `review.inchworm` in `<config_dir>/foremain/config.yaml`; defaults when
/// neither has one.
pub fn load(user: &crate::user_config::Loaded, explicit: Option<&Path>) -> Result<Config, String> {
    if let Some(p) = explicit {
        return load_file(p);
    }
    let path = user
        .path
        .as_deref()
        .map_or_else(|| "config.yaml".into(), Path::to_string_lossy)
        .into_owned();
    let Some(read) = &user.config else {
        return Ok(Config::default());
    };
    let Some(block) = read
        .clone()?
        .section("review")
        .and_then(|r| r.get("inchworm"))
        .cloned()
    else {
        return Ok(Config::default());
    };
    serde_norway::from_value::<serde_json::Value>(block)
        .and_then(|v| serde_json::from_value(v).map_err(serde::de::Error::custom))
        .map_err(|e| format!("{path} review.inchworm: {e}"))
}

/// `path` (JSON when it ends in `.json`, else YAML): the block itself or a
/// whole foremain config.
fn load_file(path: &Path) -> Result<Config, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let v: serde_json::Value = if path.extension().is_some_and(|x| x == "json") {
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?
    } else {
        serde_norway::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?
    };
    let block = v.pointer("/review/inchworm").cloned().unwrap_or(v);
    serde_json::from_value(block).map_err(|e| format!("{} review.inchworm: {e}", path.display()))
}

/// The inputs of the prompt.
#[derive(Debug, Clone)]
pub struct PromptIn<'a> {
    /// This computer.
    pub host: &'a str,
    /// Window in hours.
    pub hours: f64,
    /// The bundle file.
    pub bundle: &'a Path,
    /// The previous review's Markdown, when there is one.
    pub previous: Option<&'a Path>,
    /// The page to write.
    pub html: &'a Path,
    /// Its Markdown.
    pub md: &'a Path,
    /// The output folder.
    pub out: &'a Path,
    /// The bus for tracked items.
    pub bus: Option<&'a str>,
}

fn skill(name: &str) -> String {
    crate::skills_install::embedded()
        .get(name)
        .and_then(|s| s.get("SKILL.md"))
        .cloned()
        .unwrap_or_default()
}

/// The prompt: what to read and write, the limits, then the `inchworm` and
/// `inchworm-review` skills in full.
pub fn prompt(p: &PromptIn<'_>) -> String {
    let prev = p
        .previous
        .map_or_else(|| "none yet".to_owned(), |x| x.display().to_string());
    let tracked = match p.bus {
        Some(b) => format!(
            "Anything larger is a tracked item posted to its owner on the bus: `foremain bus post info --bus {b} --topic inchworm-review --to <owner> \"<item>\"`."
        ),
        None => "Anything larger is a tracked item: name its owner and where it is tracked in the report.".to_owned(),
    };
    format!(
        "You are running the daily inchworm doctrine review, unattended, on {host}. Your instructions are the two skills below: read `inchworm`, then follow `inchworm-review` exactly.\n\n\
The bundle of the last {hours} hours is {bundle}. You may read the records it points to (job folders, transcripts, files) to confirm a finding; quote what you measured. The previous review is {prev}.\n\n\
Write {html} and {md}. The Markdown file's first line is its title and its second line is `Top habit: <one sentence>`. Enforced fixes: open a pull request and do not merge it. {tracked} Never merge, deploy, delete outside {out}, or message a person. foremain posts the page's path on the bus after you stop; do not post it yourself. When both files exist, stop.\n\n\
<skill name=\"inchworm\">\n{inchworm}\n</skill>\n\n<skill name=\"inchworm-review\">\n{review}\n</skill>\n",
        host = p.host,
        hours = p.hours,
        bundle = p.bundle.display(),
        html = p.html.display(),
        md = p.md.display(),
        out = p.out.display(),
        inchworm = skill("inchworm").trim(),
        review = skill("inchworm-review").trim(),
    )
}

/// The newest `YYYY-MM-DD.md` in `out` other than `today`'s.
pub fn previous(out: &Path, today: &str) -> Option<PathBuf> {
    let mut v: Vec<String> = std::fs::read_dir(out)
        .ok()?
        .flatten()
        .filter_map(|e| e.file_name().to_str().map(str::to_owned))
        .filter(|n| {
            n.len() == 13
                && Path::new(n)
                    .extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case("md"))
                && n.as_bytes()[..10].iter().enumerate().all(|(i, b)| {
                    if i == 4 || i == 7 {
                        *b == b'-'
                    } else {
                        b.is_ascii_digit()
                    }
                })
                && n[..10] != *today
        })
        .collect();
    v.sort();
    v.pop().map(|n| out.join(n))
}

/// The account a run uses.
#[derive(Debug, Clone, PartialEq)]
pub enum Pick {
    /// The environment as it is, with why.
    AsIs(String),
    /// This config directory.
    Use {
        /// Short name.
        name: String,
        /// Config directory.
        dir: String,
        /// Its fullest limit, percent.
        used: f64,
    },
    /// Every account read is full: do not run.
    Full(String),
}

/// The account with the most room under `ceiling`, from the accounts view's
/// rooms. The lane cap does not apply: one headless run is not a lane, and
/// where accounts share a transcript folder every account shows every
/// session. No account whose usage was read: the environment as it is.
pub fn pick(rooms: &[Room], ceiling: f64) -> Pick {
    if rooms.iter().all(|r| r.used_percent.is_none()) {
        return Pick::AsIs(
            "no account's usage was read; running with the environment as it is".into(),
        );
    }
    let policy = Policy {
        ceiling,
        lane_cap: usize::MAX,
        ..Policy::default()
    };
    match capacity::most_room(rooms, &policy) {
        Some(r) => Pick::Use {
            name: r.name.clone(),
            dir: r.dir.clone(),
            used: r.used_percent.unwrap_or(0.0),
        },
        None => Pick::Full(format!(
            "every account is at or over {ceiling:.0}% or has a limit used up: {}",
            rooms
                .iter()
                .map(|r| format!(
                    "{} {}{}",
                    r.name,
                    r.used_percent
                        .map_or_else(|| "unread".to_owned(), |u| format!("{u:.0}%")),
                    if r.maxed { " (used up)" } else { "" }
                ))
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

fn pick_account(ctx: &Ctx, harness: &str, ceiling: f64) -> Pick {
    if harness != "claude-code" {
        return Pick::AsIs(format!("{harness}: accounts are not read for it"));
    }
    if !ctx.accounts_on() {
        return Pick::AsIs("the accounts view is off (sessions.accounts)".into());
    }
    let cache = match crate::sessions::accounts::refresh(ctx, false) {
        Ok(c) => c,
        Err(e) => return Pick::AsIs(format!("accounts not read ({e})")),
    };
    pick(&crate::sessions::limits::rooms(&cache, &[]), ceiling)
}

/// The harness's argv for a headless run.
pub fn harness_argv(harness: &str, prompt: &str, max_turns: u32) -> Result<Vec<String>, String> {
    foremain_adapters::Harness::parse(harness)
        .and_then(|h| foremain_adapters::spec(h).launch)
        .map(|launch| (launch.headless)(prompt, max_turns))
        .ok_or_else(|| {
            format!(
                "harness `{harness}` is {}\nwhy: the review runs headless in claude-code or codex so far\nfix: set review.inchworm.harness to claude-code or codex",
                foremain_core::NOT_BUILT
            )
        })
}

/// The `Top habit:` line of the Markdown, else its first line of text.
pub fn top_habit(md: &str) -> String {
    let line = md
        .lines()
        .find_map(|l| l.trim().strip_prefix("Top habit:").map(str::trim))
        .or_else(|| {
            md.lines()
                .map(str::trim)
                .find(|l| !l.is_empty() && !l.starts_with('#'))
        })
        .unwrap_or("");
    line.chars().take(300).collect()
}

fn post(
    err: &mut dyn std::io::Write,
    ctx: &Ctx,
    bus: Option<&str>,
    level: &str,
    to: Option<&str>,
    msg: &str,
) {
    let Some(bus) = bus else {
        crate::say!(
            err,
            "foremain review inchworm: no bus configured; not posted: {msg}"
        );
        return;
    };
    let r = foremain_bus::ops::open(&ctx.env, &ctx.home, Some(bus)).and_then(|o| {
        foremain_bus::ops::post(
            &o.bus,
            &o.identity,
            &foremain_bus::ops::PostOpts {
                level: level.into(),
                topic: "inchworm-review".into(),
                msg: msg.into(),
                to: to.map(str::to_owned).into_iter().collect(),
                force: true,
                ..Default::default()
            },
        )
    });
    match r {
        Ok(ev) => crate::say!(err, "posted {} on bus {bus}", ev.id),
        Err(e) => crate::say!(err, "foremain review inchworm: bus {bus}: {e}"),
    }
}

fn fail(err: &mut dyn std::io::Write, msg: &str) -> u8 {
    crate::say!(err, "foremain review inchworm: {msg}");
    1
}

/// Run `foremain review`.
pub fn run(m: &ArgMatches, sys: &crate::repo::Ctx, io: &mut crate::repo::Io<'_>) -> u8 {
    match m.subcommand() {
        Some(("inchworm", im)) => inchworm(im, sys, io),
        Some(_) => 2,
        None => diff::run(m, sys, io),
    }
}

#[allow(clippy::too_many_lines)]
fn inchworm(m: &ArgMatches, sys: &crate::repo::Ctx, io: &mut crate::repo::Io<'_>) -> u8 {
    let ctx = match Ctx::from_repo(sys) {
        Ok(c) => c,
        Err(e) => return fail(io.err, &e),
    };
    let cfg = match load(
        &crate::user_config::load(ctx.env.vars()),
        m.get_one::<String>("config").map(Path::new),
    ) {
        Ok(c) => c,
        Err(e) => return fail(io.err, &e),
    };
    let hours = m
        .get_one::<f64>("hours")
        .copied()
        .or(cfg.hours)
        .unwrap_or(24.0);
    if hours.is_nan() || hours <= 0.0 {
        return fail(io.err, "--hours must be above 0");
    }
    let date = foremain_core::time::utc_seconds(ctx.now)[..10].to_owned();
    let expand = |p: &str| collect::expand(p, &ctx.home, &date);
    let out = m
        .get_one::<String>("out-dir")
        .map(|s| expand(s))
        .or_else(|| cfg.out_dir.as_deref().map(expand))
        .unwrap_or_else(|| ctx.state.join("review/inchworm"));
    if let Err(e) = std::fs::create_dir_all(&out) {
        return fail(io.err, &format!("{}: {e}", out.display()));
    }
    let bus = cfg.bus.clone().or_else(|| ctx.config.bus.clone());
    #[allow(clippy::cast_possible_truncation)]
    let w = Window {
        since: ctx.now - (hours * 3600.0) as i64,
        now: ctx.now,
        home: ctx.home.clone(),
        host: ctx.machine.clone(),
        bus: bus.clone(),
        otel_url: crate::otel::report::url(|k| sys.var(k)),
    };
    let sources = if cfg.sources.is_empty() {
        collect::default_sources(bus.as_deref())
    } else {
        cfg.sources.clone()
    };
    let bundle_path = out.join(format!("bundle-{date}.md"));
    let text = collect::bundle(&sources, &w);
    if let Err(e) = std::fs::write(&bundle_path, &text) {
        return fail(io.err, &format!("{}: {e}", bundle_path.display()));
    }
    crate::say!(
        io.err,
        "bundle {} ({} bytes, {} sources)",
        bundle_path.display(),
        text.len(),
        sources.len()
    );
    let (html, md) = (
        out.join(format!("{date}.html")),
        out.join(format!("{date}.md")),
    );
    let prev = previous(&out, &date);
    let pr = prompt(&PromptIn {
        host: &ctx.machine,
        hours,
        bundle: &bundle_path,
        previous: prev.as_deref(),
        html: &html,
        md: &md,
        out: &out,
        bus: bus.as_deref(),
    });
    let harness = cfg.harness.as_deref().unwrap_or("claude-code");
    let argv = match harness_argv(harness, &pr, cfg.max_turns.unwrap_or(80)) {
        Ok(a) => a,
        Err(e) => return fail(io.err, &e),
    };
    let chosen = pick_account(&ctx, harness, cfg.ceiling_pct.unwrap_or(90.0));
    let why = match &chosen {
        Pick::AsIs(w) | Pick::Full(w) => w.clone(),
        Pick::Use { name, used, .. } => format!("account {name} at {used:.0}%"),
    };
    if m.get_flag("dry-run") {
        crate::say!(io.out, "{pr}");
        crate::say!(
            io.err,
            "would run {harness} ({why}); writes {} and {}",
            html.display(),
            md.display()
        );
        return 0;
    }
    let to = cfg.notify_to.as_deref();
    if let Pick::Full(w) = &chosen {
        post(
            io.err,
            &ctx,
            bus.as_deref(),
            "warn",
            to,
            &format!(
                "INCHWORM REVIEW {date} did not run on {}: {w}. Bundle: {}",
                ctx.machine,
                bundle_path.display()
            ),
        );
        crate::say!(io.err, "not running: {w}");
        return 2;
    }
    let workdir = cfg.workdir.as_deref().map_or_else(|| out.clone(), expand);
    let mut cmd = foremain_sys::proc::Cmd::new(&argv[0])
        .args(&argv[1..])
        .dir(Some(&workdir))
        .timeout(Duration::from_secs(60 * cfg.timeout_min.unwrap_or(50)))
        .own_timeout();
    if let Pick::Use { dir, .. } = &chosen {
        let default = ctx.claude();
        let same = std::fs::canonicalize(dir).ok() == std::fs::canonicalize(&default).ok();
        cmd = if same {
            cmd.env_remove("CLAUDE_CONFIG_DIR")
        } else {
            cmd.env("CLAUDE_CONFIG_DIR", dir)
        };
    }
    let log = out.join(format!("run-{date}.log"));
    crate::say!(io.err, "running {harness} ({why}); log {}", log.display());
    let (rc, body) = match cmd.run() {
        Outcome::Success(o) => ("0".to_owned(), format!("{}{}", o.stdout, o.stderr)),
        Outcome::Failed(o) => (
            o.code.map_or_else(|| "signal".into(), |c| c.to_string()),
            format!("{}{}", o.stdout, o.stderr),
        ),
        Outcome::NotFound => (
            "not found".into(),
            format!("{} not found on PATH\n", argv[0]),
        ),
        Outcome::TimedOut(d) => (
            "timeout".into(),
            format!("killed after {} s\n", d.as_secs()),
        ),
        Outcome::Error(e) => ("error".into(), format!("{e}\n")),
    };
    if let Err(e) = std::fs::write(&log, body) {
        crate::say!(io.err, "foremain review inchworm: {}: {e}", log.display());
    }
    let page_md = std::fs::read_to_string(&md).ok();
    if !html.is_file() || page_md.is_none() {
        post(
            io.err,
            &ctx,
            bus.as_deref(),
            "warn",
            to,
            &format!(
                "INCHWORM REVIEW {date} FAILED on {} (exit {rc}, {why}): no page written. Log {}, bundle {}.",
                ctx.machine,
                log.display(),
                bundle_path.display()
            ),
        );
        return fail(
            io.err,
            &format!("no page written (exit {rc}); log {}", log.display()),
        );
    }
    post(
        io.err,
        &ctx,
        bus.as_deref(),
        "info",
        to,
        &format!(
            "INCHWORM REVIEW {date} ready on {}: {} -- publish it and put the link where the person reads the day's status. Top habit: {}",
            ctx.machine,
            html.display(),
            top_habit(page_md.as_deref().unwrap_or(""))
        ),
    );
    crate::say!(io.out, "{}\n{}", html.display(), md.display());
    0
}

// ── the keeper's daily start ──

/// `HH:MM` to minutes past midnight.
pub fn parse_at(at: &str) -> Option<i64> {
    let (h, m) = at.trim().split_once(':')?;
    let (h, m): (i64, i64) = (h.parse().ok()?, m.parse().ok()?);
    ((0..24).contains(&h) && (0..60).contains(&m)).then_some(h * 60 + m)
}

/// The review is due: past `at` (UTC) today and not started today.
pub fn due(now: i64, at_min: i64, last: Option<&str>) -> bool {
    let today = &foremain_core::time::utc_seconds(now)[..10];
    now.rem_euclid(86_400) / 60 >= at_min && last.map(str::trim) != Some(today)
}

/// One keeper pass: start `foremain review inchworm` as its own process when
/// it is due. Returns a line for the keeper's log when it started one or
/// could not.
pub fn keeper_pass(ctx: &Ctx) -> Option<String> {
    let cfg = load(&crate::user_config::load(ctx.env.vars()), None).ok()?;
    let at = cfg.at.as_deref()?;
    let Some(at_min) = parse_at(at) else {
        return Some(format!(
            "review.inchworm.at `{at}` is not HH:MM; not scheduled"
        ));
    };
    let mark = ctx.keeper_dir().join("review-inchworm.last");
    let last = std::fs::read_to_string(&mark).ok();
    if !due(ctx.now, at_min, last.as_deref()) {
        return None;
    }
    let today = foremain_core::time::utc_seconds(ctx.now)[..10].to_owned();
    // Marked before starting: a run that fails is reported on the bus by
    // the run itself and is not retried in a loop.
    if let Err(e) =
        std::fs::create_dir_all(ctx.keeper_dir()).and_then(|()| std::fs::write(&mark, &today))
    {
        return Some(format!("inchworm review: {}: {e}", mark.display()));
    }
    let exe = std::env::current_exe().ok()?;
    let log = ctx.state.join("review-inchworm.log");
    let file = crate::hook::state::open_log(&log).ok()?;
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["review", "inchworm"])
        .stdin(std::process::Stdio::null())
        .stdout(file.try_clone().ok()?)
        .stderr(file);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    match cmd.spawn() {
        Ok(mut child) => {
            let pid = child.id();
            // Reaped on its own thread so the keeper leaves no zombie.
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            Some(format!(
                "started the inchworm review for {today} (pid {pid}); log {}",
                log.display()
            ))
        }
        Err(e) => Some(format!("inchworm review did not start: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn room(name: &str, used: Option<f64>) -> Room {
        Room {
            name: name.into(),
            dir: format!("/h/.claude-acct-{name}"),
            used_percent: used,
            maxed: false,
            sessions: 0,
        }
    }

    #[test]
    fn pick_takes_the_most_room_or_refuses_or_runs_as_is() {
        let mut busy = room("b", Some(20.0));
        busy.sessions = 60;
        assert_eq!(
            pick(&[room("a", Some(70.0)), busy], 90.0),
            Pick::Use {
                name: "b".into(),
                dir: "/h/.claude-acct-b".into(),
                used: 20.0
            }
        );
        assert!(matches!(
            pick(&[room("a", Some(95.0)), room("b", None)], 90.0),
            Pick::Full(w) if w.contains("a 95%") && w.contains("b unread")
        ));
        assert!(matches!(pick(&[room("a", None)], 90.0), Pick::AsIs(_)));
        assert!(matches!(pick(&[], 90.0), Pick::AsIs(_)));
    }

    #[test]
    fn the_config_is_read_from_a_json_file_or_the_user_config() {
        let t = tempfile::tempdir().unwrap();
        let j = t.path().join("c.json");
        std::fs::write(
            &j,
            r#"{"sources":[{"name":"t","kind":"command","run":"echo \"x\"","timeout":30}],
               "out_dir":"~/r","notify_to":"session:abc","accounts":{"default":""},"ceiling_pct":85}"#,
        )
        .unwrap();
        let user = |d: &Path| {
            crate::user_config::load(&foremain_sys::ctx::Vars::from_pairs([(
                "XDG_CONFIG_HOME",
                d.to_str().unwrap(),
            )]))
        };
        let c = load(&user(t.path()), Some(&j)).unwrap();
        assert_eq!(c.sources[0].run.as_deref(), Some("echo \"x\""));
        assert_eq!(c.notify_to.as_deref(), Some("session:abc"));
        assert_eq!(c.ceiling_pct, Some(85.0));
        std::fs::create_dir_all(t.path().join("foremain")).unwrap();
        std::fs::write(
            t.path().join("foremain/config.yaml"),
            "sessions:\n  bus: b\nreview:\n  inchworm:\n    at: \"06:30\"\n    harness: codex\n    sources:\n      - {name: tokens, kind: otel, days: 1}\n",
        )
        .unwrap();
        let c = load(&user(t.path()), None).unwrap();
        assert_eq!(c.at.as_deref(), Some("06:30"));
        assert_eq!(c.sources[0].days, Some(1));
        let none = tempfile::tempdir().unwrap();
        assert!(load(&user(none.path()), None).unwrap().at.is_none());
        assert!(load(&user(none.path()), Some(&none.path().join("x.yaml"))).is_err());
    }

    #[test]
    fn the_prompt_carries_both_skills_and_the_paths() {
        let p = prompt(&PromptIn {
            host: "h1",
            hours: 24.0,
            bundle: Path::new("/o/bundle-2026-01-02.md"),
            previous: Some(Path::new("/o/2026-01-01.md")),
            html: Path::new("/o/2026-01-02.html"),
            md: Path::new("/o/2026-01-02.md"),
            out: Path::new("/o"),
            bus: Some("b"),
        });
        assert!(p.contains("The bundle of the last 24 hours is /o/bundle-2026-01-02.md"));
        assert!(p.contains("The previous review is /o/2026-01-01.md"));
        assert!(p.contains("Write /o/2026-01-02.html and /o/2026-01-02.md"));
        assert!(p.contains("foremain bus post info --bus b"));
        assert!(p.contains("<skill name=\"inchworm\">\n---\nname: inchworm\n"));
        assert!(p.contains("<skill name=\"inchworm-review\">\n---\nname: inchworm-review\n"));
        assert!(
            p.contains("foremain review inchworm"),
            "the review skill names the command"
        );
    }

    #[test]
    fn previous_is_the_newest_dated_markdown_but_today() {
        let t = tempfile::tempdir().unwrap();
        for f in [
            "2026-01-01.md",
            "2026-01-03.md",
            "2026-01-04.md",
            "bundle-2026-01-03.md",
            "notes.md",
        ] {
            std::fs::write(t.path().join(f), "").unwrap();
        }
        assert_eq!(
            previous(t.path(), "2026-01-04"),
            Some(t.path().join("2026-01-03.md"))
        );
        assert_eq!(previous(&t.path().join("none"), "x"), None);
    }

    #[test]
    fn argv_per_harness() {
        let a = harness_argv("claude-code", "P", 80).unwrap();
        assert_eq!(a[..3], ["claude", "-p", "P"]);
        assert!(a.ends_with(&["--max-turns".to_owned(), "80".to_owned()]));
        assert_eq!(
            harness_argv("codex", "P", 1).unwrap()[..2],
            ["codex", "exec"]
        );
        assert!(harness_argv("pi", "P", 1).unwrap_err().contains("fix:"));
    }

    #[test]
    fn top_habit_line_or_first_text() {
        assert_eq!(
            top_habit("# Review\nTop habit: waiting in the turn.\n\nmore"),
            "waiting in the turn."
        );
        assert_eq!(top_habit("# Review\n\nCost: 3 h.\n"), "Cost: 3 h.");
    }

    #[test]
    fn due_once_a_day_at_or_after_the_time() {
        let at = parse_at("06:30").unwrap();
        let day = foremain_core::time::parse_utc_seconds("2026-01-02T00:00:00Z").unwrap();
        assert!(!due(day + 6 * 3600, at, None));
        assert!(due(day + 6 * 3600 + 30 * 60, at, None));
        assert!(due(day + 20 * 3600, at, Some("2026-01-01\n")));
        assert!(!due(day + 20 * 3600, at, Some("2026-01-02")));
        assert_eq!(parse_at("24:00"), None);
        assert_eq!(parse_at("7:05"), Some(425));
    }
}
