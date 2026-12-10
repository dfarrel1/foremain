//! `foremain drive` (design 42): start, prompt and stop agent sessions on the
//! computer that holds the harness logins, from another computer of the same
//! party over the bus, within a grant that computer's person wrote.
//!
//! The decision is [`foremain_core::drive::check`]. This module is the I/O
//! around it: the sender signs a request with its bus machine key and posts
//! it to the `internal` namespace (topic `drive`); `abusd` carries it to the
//! holder; on the holder, `foremain drive tick` (and the session keeper, each
//! pass) reads new requests addressed to it, decides each, records its
//! nonce before acting, acts, posts the outcome (topic `drive-result`) and
//! writes one line to `audit.jsonl`. A driven session runs headless in its
//! own track worktree under the account's own config directory; the request
//! never carries the directory, a credential or a command.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use base64::Engine;
use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_bus::env::Env;
use foremain_core::bus::Trust;
use foremain_core::drive::{
    self, Allowed, Context, Grant, GrantFile, Mode, Origin, Request, Signed, Verb,
};
use foremain_core::time::utc_seconds;
use foremain_sys::paths::Paths;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::hook::state;

/// Topic of a request on the bus.
pub const TOPIC: &str = "drive";
/// Topic of an outcome or a session's state change.
pub const RESULT_TOPIC: &str = "drive-result";
/// How long a used nonce is remembered: longer than any request lives.
const NONCE_KEEP_SECS: i64 = 900;

/// The verbs that run.
pub const BUILT: &[&str] = &[
    "grant", "revoke", "list", "start", "send", "stop", "follow", "tick", "approve",
];

fn opt(name: &'static str, value: &'static str, help: &'static str) -> Arg {
    Arg::new(name).long(name).value_name(value).help(help)
}

fn bus_arg() -> Arg {
    opt("bus", "BUS", "The bus [default: this repository's]")
}

fn grant_command() -> Command {
    Command::new("grant")
        .about("On the holder: let a principal start sessions here, within these limits")
        .arg(
            Arg::new("principal")
                .required(true)
                .help("A key ID from trust.json, or phone:<device>"),
        )
        .arg(
            opt(
                "repo",
                "NAME=PATH",
                "A repository it may use, by name and absolute path",
            )
            .action(ArgAction::Append)
            .required(true),
        )
        .arg(
            opt("harness", "HARNESS", "claude-code or codex")
                .action(ArgAction::Append)
                .required(true),
        )
        .arg(
            opt("account", "NAME", "An account name on this computer")
                .action(ArgAction::Append)
                .required(true),
        )
        .arg(opt("max-mode", "MODE", "plan, ask or edits").required(true))
        .arg(opt("max-turns", "N", "Turns per session").required(true))
        .arg(opt("max-budget-usd", "USD", "Spending per session").required(true))
        .arg(opt("max-sessions", "N", "Sessions at once").default_value("1"))
        .arg(
            opt(
                "expires",
                "TIME",
                "When the grant ends, RFC 3339 UTC seconds",
            )
            .required(true),
        )
        .arg(
            Arg::new("ask-first")
                .long("ask-first")
                .action(ArgAction::SetTrue)
                .help("Hold each start until `drive approve`"),
        )
}

/// The `drive` command group.
pub fn command() -> Command {
    Command::new("drive")
        .about(
            "Start, prompt and stop sessions on the computer that holds the accounts (design 42)",
        )
        .subcommand_required(true)
        .subcommand(grant_command())
        .subcommand(
            Command::new("revoke")
                .about("On the holder: remove a principal's grant")
                .arg(Arg::new("principal").required(true))
                .arg(
                    Arg::new("stop")
                        .long("stop")
                        .action(ArgAction::SetTrue)
                        .help("Also stop its running sessions"),
                )
                .arg(bus_arg()),
        )
        .subcommand(Command::new("list").about("On the holder: the grants and the driven sessions"))
        .subcommand(
            Command::new("start")
                .about("Ask a holder to start a session")
                .arg(opt("on", "MACHINE", "The holder's machine name").required(true))
                .arg(opt("repo", "NAME", "Repository name from the holder's grant").required(true))
                .arg(opt("harness", "HARNESS", "claude-code or codex").required(true))
                .arg(opt("account", "NAME", "Account name on the holder").required(true))
                .arg(opt("brief", "FILE", "The brief; - reads standard input").required(true))
                .arg(opt("mode", "MODE", "plan, ask or edits"))
                .arg(opt("max-turns", "N", "Turn cap"))
                .arg(opt("max-budget-usd", "USD", "Spending cap"))
                .arg(bus_arg()),
        )
        .subcommand(
            Command::new("send")
                .about("Send text to a session this computer started")
                .arg(opt("on", "MACHINE", "The holder's machine name").required(true))
                .arg(Arg::new("session").required(true))
                .arg(Arg::new("text").required(true))
                .arg(bus_arg()),
        )
        .subcommand(
            Command::new("stop")
                .about("Stop a session this computer started")
                .arg(opt("on", "MACHINE", "The holder's machine name").required(true))
                .arg(Arg::new("session").required(true))
                .arg(bus_arg()),
        )
        .subcommand(
            Command::new("follow")
                .about("Outcomes and state changes of drive requests, from the bus")
                .arg(Arg::new("session").help("Only this session or request nonce"))
                .arg(bus_arg()),
        )
        .subcommand(
            Command::new("tick")
                .about("On the holder: decide and act on new requests once (the keeper runs this)")
                .arg(bus_arg()),
        )
        .subcommand(
            Command::new("approve")
                .about("On the holder: start a request held for the person's approval")
                .arg(Arg::new("nonce").required(true))
                .arg(bus_arg()),
        )
}

/// Run a `drive` verb.
pub fn run(m: &ArgMatches, sys: &crate::repo::Ctx, io: &mut crate::repo::Io<'_>) -> u8 {
    let env = sys.bus_env();
    let dir = sys.cwd.clone();
    let now = now();
    let r = match m.subcommand() {
        Some(("grant", a)) => grant(&env, a, now),
        Some(("revoke", a)) => revoke(&env, &dir, a),
        Some(("list", _)) => list(&env),
        Some(("start" | "send" | "stop", a)) => {
            send_request(&env, &dir, m.subcommand_name().unwrap_or(""), a, now)
        }
        Some(("follow", a)) => follow(&env, &dir, a),
        Some(("tick", a)) => {
            tick(&env, &dir, s(a, "bus").as_deref(), now).map(|lines| lines.join("\n"))
        }
        Some(("approve", a)) => approve(&env, &dir, a, now),
        _ => Err("drive: unknown verb".into()),
    };
    match r {
        Ok(out) => {
            if !out.is_empty() {
                crate::say!(io.out, "{out}");
            }
            0
        }
        Err(e) => {
            crate::say!(io.err, "{e}");
            1
        }
    }
}

fn s(m: &ArgMatches, k: &str) -> Option<String> {
    m.try_get_one::<String>(k).ok().flatten().cloned()
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

// ---------- files ----------

fn paths(env: &Env) -> Paths {
    env.paths()
}

/// `${XDG_CONFIG_HOME}/foremain/drive.yaml`.
pub fn grants_path(env: &Env) -> Result<PathBuf, String> {
    Ok(paths(env)
        .config()
        .map_err(|e| e.to_string())?
        .join("drive.yaml"))
}

fn state_dir(env: &Env) -> Result<PathBuf, String> {
    let d = paths(env).state().map_err(|e| e.to_string())?.join("drive");
    fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
    Ok(d)
}

fn load_grants(env: &Env) -> Result<GrantFile, String> {
    let p = grants_path(env)?;
    match fs::read_to_string(&p) {
        Ok(t) => GrantFile::parse(&t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => GrantFile::parse(""),
        Err(e) => Err(format!("{}: {e}", p.display())),
    }
}

fn save_grants(env: &Env, g: &GrantFile) -> Result<(), String> {
    let p = grants_path(env)?;
    let text = serde_norway::to_string(g).map_err(|e| e.to_string())?;
    GrantFile::parse(&text)?;
    state::write_private(&p, text.as_bytes()).map_err(|e| format!("{}: {e}", p.display()))
}

fn read_json<T: for<'de> Deserialize<'de> + Default>(p: &Path) -> T {
    fs::read_to_string(p)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn write_json<T: Serialize>(p: &Path, v: &T) -> Result<(), String> {
    let t = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
    state::write_private(p, t.as_bytes()).map_err(|e| format!("{}: {e}", p.display()))
}

fn audit(env: &Env, line: &serde_json::Value) {
    if let Ok(d) = paths(env).state() {
        let _ = state::append_log(&d.join("audit.jsonl"), &line.to_string());
    }
}

/// One session this computer started for a principal.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Driven {
    /// `d-` and the first 12 characters of the request's nonce.
    pub id: String,
    /// Who asked for it.
    pub principal: String,
    /// Harness.
    pub harness: String,
    /// Account name.
    pub account: String,
    /// Repository name.
    pub repo: String,
    /// The track worktree.
    pub worktree: String,
    /// The harness's own session ID (Claude Code `--session-id`).
    pub harness_session: String,
    /// Process group of the running harness.
    pub pid: u32,
    /// `running`, `exited` or `stopped`.
    pub state: String,
    /// Messages waiting for the session's current run to end.
    #[serde(default)]
    pub queue: Vec<String>,
    /// The effective caps.
    pub mode: String,
    /// Turn cap.
    pub max_turns: u32,
    /// Budget cap.
    pub max_budget_usd: f64,
    /// The bus its request and outcome were on, where its end is posted;
    /// `None` is the default bus.
    #[serde(default)]
    pub bus: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Held {
    /// Requests held for the person's approval, by nonce: the request body
    /// and its signer, decided again at approval.
    held: BTreeMap<String, Signed>,
}

// ---------- the holder's person ----------

fn grant(env: &Env, a: &ArgMatches, now: i64) -> Result<String, String> {
    let mut g = load_grants(env)?;
    let principal = s(a, "principal").unwrap_or_default();
    let many = |k: &str| -> Vec<String> {
        a.get_many::<String>(k)
            .map_or_else(Vec::new, |v| v.cloned().collect())
    };
    let mut names = Vec::new();
    for r in many("repo") {
        let (n, p) = r
            .split_once('=')
            .ok_or("drive grant: --repo takes NAME=PATH")?;
        g.repos.insert(n.to_owned(), p.to_owned());
        names.push(n.to_owned());
    }
    let num = |k: &str| -> Result<u32, String> {
        s(a, k)
            .unwrap_or_default()
            .parse()
            .map_err(|_| format!("drive grant: --{k} is not a number"))
    };
    let mode = Mode::parse(&s(a, "max-mode").unwrap_or_default())
        .map_err(|c| format!("drive grant: --max-mode refused ({c:?}): use plan, ask or edits"))?;
    let entry = Grant {
        principal: principal.clone(),
        repos: names,
        harnesses: many("harness"),
        accounts: many("account"),
        max_mode: mode,
        max_turns: num("max-turns")?,
        max_budget_usd: s(a, "max-budget-usd")
            .unwrap_or_default()
            .parse()
            .map_err(|_| "drive grant: --max-budget-usd is not a number")?,
        max_sessions: num("max-sessions")?,
        expires: s(a, "expires").unwrap_or_default(),
        ask_first: a.get_flag("ask-first"),
    };
    g.grants.retain(|x| x.principal != principal);
    g.grants.push(entry);
    save_grants(env, &g)?;
    audit(
        env,
        &json!({"ts": utc_seconds(now), "kind": "drive-grant", "principal": principal}),
    );
    Ok(format!("drive: granted {principal}"))
}

fn revoke(env: &Env, dir: &Path, a: &ArgMatches) -> Result<String, String> {
    let principal = s(a, "principal").unwrap_or_default();
    let mut g = load_grants(env)?;
    let before = g.grants.len();
    g.grants.retain(|x| x.principal != principal);
    save_grants(env, &g)?;
    let mut unposted = Vec::new();
    let mut out = vec![format!(
        "drive: revoked {principal} ({} grant)",
        before - g.grants.len()
    )];
    if a.get_flag("stop") {
        let p = state_dir(env)?.join("sessions.json");
        let mut ss: Vec<Driven> = read_json(&p);
        let mut stopped: Vec<(String, Option<String>)> = Vec::new();
        for d in ss
            .iter_mut()
            .filter(|d| d.principal == principal && d.state == "running")
        {
            stop_group(d.pid);
            d.state = "stopped".into();
            d.queue.clear();
            out.push(format!("drive: stopped {}", d.id));
            stopped.push((d.id.clone(), d.bus.clone().or_else(|| s(a, "bus"))));
        }
        write_json(&p, &ss)?;
        // Followers see the session end, on the bus its start was on:
        // `poll` reports only running sessions.
        for (id, bus) in stopped {
            let msg =
                json!({"session": id, "state": "stopped", "signer_id": principal, "by": "revoke"});
            if let Err(e) = post(env, dir, bus.as_deref(), RESULT_TOPIC, &msg.to_string()) {
                unposted.push(format!(
                    "drive: {id} is stopped, but its stop is not on the bus: {e}"
                ));
            }
        }
    }
    audit(
        env,
        &json!({"ts": utc_seconds(now()), "kind": "drive-revoke", "principal": principal, "stop": a.get_flag("stop")}),
    );
    if unposted.is_empty() {
        Ok(out.join("\n"))
    } else {
        out.extend(unposted);
        Err(out.join("\n"))
    }
}

fn list(env: &Env) -> Result<String, String> {
    let g = load_grants(env)?;
    let ss: Vec<Driven> = read_json(&state_dir(env)?.join("sessions.json"));
    let mut out = Vec::new();
    if g.grants.is_empty() {
        out.push("drive: no grants; drive is off on this computer".to_owned());
    }
    for x in &g.grants {
        out.push(format!(
            "grant {} repos={} harnesses={} accounts={} max_mode={} turns={} budget={} sessions={} expires={}{}",
            x.principal, x.repos.join(","), x.harnesses.join(","), x.accounts.join(","),
            x.max_mode.as_str(), x.max_turns, x.max_budget_usd, x.max_sessions, x.expires,
            if x.ask_first { " ask-first" } else { "" }
        ));
    }
    for d in &ss {
        out.push(format!(
            "session {} {} by {} in {} ({}, {})",
            d.id, d.state, d.principal, d.repo, d.harness, d.account
        ));
    }
    Ok(out.join("\n"))
}

// ---------- the sender ----------

fn machine_seed(env: &Env) -> Result<[u8; 32], String> {
    let p = env
        .config_dir()
        .map_err(|e| e.to_string())?
        .join("machine.key");
    let t = fs::read_to_string(&p)
        .map_err(|e| format!("drive: {}: {e}\nfix: abusd keygen", p.display()))?;
    base64::engine::general_purpose::STANDARD
        .decode(t.trim())
        .ok()
        .and_then(|b| <[u8; 32]>::try_from(b).ok())
        .ok_or_else(|| format!("drive: {} does not hold a 32-byte key", p.display()))
}

fn nonce() -> Result<String, String> {
    let mut b = [0u8; 16];
    fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b))
        .map_err(|e| format!("drive: /dev/urandom: {e}"))?;
    Ok(hex::encode(b))
}

fn post(env: &Env, dir: &Path, bus: Option<&str>, topic: &str, msg: &str) -> Result<(), String> {
    let o = foremain_bus::ops::open(env, dir, bus).map_err(|e| format!("drive: bus: {e}"))?;
    let p = foremain_bus::ops::PostOpts {
        topic: topic.into(),
        msg: msg.into(),
        force: true,
        ..Default::default()
    };
    foremain_bus::ops::post(&o.bus, &o.identity, &p).map_err(|e| format!("drive: bus: {e}"))?;
    Ok(())
}

/// Post a signed request byte for byte. The bus's redaction would change a
/// signed body, so the request skips it; [`drive::check_text`] has already
/// refused any text redaction would touch, and the holder checks again.
fn post_request(env: &Env, dir: &Path, bus: Option<&str>, signed: &Signed) -> Result<(), String> {
    let o = foremain_bus::ops::open(env, dir, bus).map_err(|e| format!("drive: bus: {e}"))?;
    let mut ev = o
        .bus
        .new_event(&o.identity)
        .map_err(|e| format!("drive: bus: {e}"))?;
    ev.topic = TOPIC.into();
    ev.msg = serde_json::to_string(signed).map_err(|e| e.to_string())?;
    o.bus
        .append(&ev, true)
        .map_err(|e| format!("drive: bus: {e}"))
}

fn send_request(
    env: &Env,
    dir: &Path,
    verb: &str,
    a: &ArgMatches,
    now: i64,
) -> Result<String, String> {
    let brief = match (verb, s(a, "brief")) {
        ("start", Some(f)) if f == "-" => {
            let mut t = String::new();
            std::io::stdin()
                .read_to_string(&mut t)
                .map_err(|e| e.to_string())?;
            Some(t)
        }
        ("start", Some(f)) => Some(fs::read_to_string(&f).map_err(|e| format!("drive: {f}: {e}"))?),
        ("send", _) => s(a, "text"),
        _ => None,
    };
    let req = Request {
        schema_version: drive::SCHEMA_VERSION,
        nonce: nonce()?,
        verb: match verb {
            "start" => Verb::Start,
            "send" => Verb::Send,
            _ => Verb::Stop,
        },
        holder: s(a, "on").unwrap_or_default(),
        issued: utc_seconds(now),
        expires: utc_seconds(now + 120),
        repo: s(a, "repo"),
        harness: s(a, "harness"),
        account: s(a, "account"),
        mode: s(a, "mode"),
        max_turns: s(a, "max-turns")
            .map(|v| v.parse().map_err(|_| "drive: --max-turns is not a number"))
            .transpose()?,
        max_budget_usd: s(a, "max-budget-usd")
            .map(|v| {
                v.parse()
                    .map_err(|_| "drive: --max-budget-usd is not a number")
            })
            .transpose()?,
        session: s(a, "session"),
        brief,
    };
    drive::check_text(&req).map_err(|r| format!("drive: not sent: {r}"))?;
    let signed = drive::sign_with_seed(&machine_seed(env)?, &req);
    post_request(env, dir, s(a, "bus").as_deref(), &signed)?;
    Ok(format!(
        "drive: {verb} sent to {} (request {})",
        req.holder, req.nonce
    ))
}

fn follow(env: &Env, dir: &Path, a: &ArgMatches) -> Result<String, String> {
    let o = foremain_bus::ops::open(env, dir, s(a, "bus").as_deref())
        .map_err(|e| format!("drive: bus: {e}"))?;
    let (recs, _) = o
        .bus
        .read("internal", 0)
        .map_err(|e| format!("drive: bus: {e}"))?;
    let want = s(a, "session");
    let out: Vec<String> = recs
        .iter()
        .filter(|r| r.event.topic == RESULT_TOPIC)
        .filter(|r| want.as_deref().is_none_or(|w| r.event.msg.contains(w)))
        .map(|r| {
            format!(
                "{} {}",
                r.event.ts,
                foremain_core::redact::text(&r.event.msg)
            )
        })
        .collect();
    Ok(out.join("\n"))
}

// ---------- the holder ----------

/// Decide and act on the requests posted since the last tick. Returns one
/// line per request or state change.
pub fn tick(env: &Env, dir: &Path, bus: Option<&str>, now: i64) -> Result<Vec<String>, String> {
    let grants = load_grants(env)?;
    let held_path = state_dir(env)?.join("held.json");
    let held: Held = read_json(&held_path);
    // With no grant, requests are passed over, not answered: drive is off.
    let off = grants.grants.is_empty() && held.held.is_empty();
    let cfg = foremain_bus::location::load_config(env).map_err(|e| format!("drive: {e}"))?;
    let o = foremain_bus::ops::open(env, dir, bus).map_err(|e| format!("drive: bus: {e}"))?;
    let sd = state_dir(env)?;
    let (bus_name, _) = foremain_bus::location::resolve_bus(env, dir, bus)
        .map_err(|e| format!("drive: bus: {e}"))?;
    let cursor_path = sd.join(format!(
        "cursor-{}",
        foremain_bus::file::safe_name(&bus_name)
    ));
    // The first look starts at the end of the bus: a request posted before
    // this computer ever looked is passed over, never acted on later.
    let first = !cursor_path.exists();
    let since: u64 = fs::read_to_string(&cursor_path)
        .ok()
        .and_then(|t| t.trim().parse().ok())
        .unwrap_or(0);
    let (recs, end) = o
        .bus
        .read("internal", since)
        .map_err(|e| format!("drive: bus: {e}"))?;
    write_json_text(&cursor_path, &end.to_string())?;
    let mut lines = Vec::new();
    if first || off {
        lines.extend(poll(env, dir, bus)?);
        return Ok(lines);
    }
    for r in recs.iter().filter(|r| r.event.topic == TOPIC) {
        let Ok(signed) = serde_json::from_str::<Signed>(&r.event.msg) else {
            continue;
        };
        let for_me = serde_json::from_str::<serde_json::Value>(&signed.body)
            .ok()
            .and_then(|v| {
                v.get("holder")
                    .and_then(|h| h.as_str())
                    .map(|h| h == cfg.machine)
            })
            .unwrap_or(false);
        if !for_me {
            continue;
        }
        lines.push(handle(env, dir, bus, &cfg, &grants, &signed, now)?);
    }
    lines.extend(poll(env, dir, bus)?);
    Ok(lines)
}

fn write_json_text(p: &Path, t: &str) -> Result<(), String> {
    state::write_private(p, t.as_bytes()).map_err(|e| format!("{}: {e}", p.display()))
}

fn trust(env: &Env) -> Result<Trust, String> {
    let p = env
        .config_dir()
        .map_err(|e| e.to_string())?
        .join("trust.json");
    match fs::read_to_string(&p) {
        Ok(t) => Trust::parse(&t).map_err(|e| format!("drive: {}: {e}", p.display())),
        Err(_) => Ok(Trust::default()),
    }
}

/// Decide one request with the holder's current facts.
fn decide(
    env: &Env,
    cfg: &foremain_bus::location::Config,
    grants: &GrantFile,
    signed: &Signed,
    now: i64,
) -> Result<Result<Allowed, drive::Refusal>, String> {
    decide_from(env, cfg, grants, Some(signed), None, &signed.body, now)
}

/// Decide a request from the bus (`signed`) or from a phone `foremain
/// serve` authenticated (`device`), with the holder's current facts.
fn decide_from(
    env: &Env,
    cfg: &foremain_bus::location::Config,
    grants: &GrantFile,
    signed: Option<&Signed>,
    device: Option<&str>,
    body: &str,
    now: i64,
) -> Result<Result<Allowed, drive::Refusal>, String> {
    let sd = state_dir(env)?;
    let mut nonces: BTreeMap<String, i64> = read_json(&sd.join("nonces.json"));
    nonces.retain(|_, t| now - *t <= NONCE_KEEP_SECS);
    let ss: Vec<Driven> = read_json(&sd.join("sessions.json"));
    let trust = trust(env)?;
    let seen = |n: &str| nonces.contains_key(n);
    let running = |p: &str| {
        u32::try_from(
            ss.iter()
                .filter(|d| d.principal == p && d.state == "running")
                .count(),
        )
        .unwrap_or(u32::MAX)
    };
    let owner = |id: &str| ss.iter().find(|d| d.id == id).map(|d| d.principal.clone());
    let ctx = Context {
        now,
        holder: &cfg.machine,
        own_party: &cfg.party,
        nonce_seen: &seen,
        running: &running,
        session_owner: &owner,
    };
    let origin = match (signed, device) {
        (Some(signed), _) => Origin::Signed {
            signed,
            trust: &trust,
        },
        (None, Some(device)) => Origin::Phone { device, body },
        (None, None) => return Err("drive: a request with no origin".into()),
    };
    let d = drive::check(origin, grants, &ctx);
    if let Ok(a) = &d {
        // The nonce is recorded before anything is done, so a crash between
        // the two cannot let the same request act twice.
        nonces.insert(a.nonce.clone(), now);
    } else if let Ok(v) = serde_json::from_str::<serde_json::Value>(body)
        && let Some(n) = v.get("nonce").and_then(|n| n.as_str())
        && n.len() <= 128
    {
        nonces.insert(n.to_owned(), now);
    }
    write_json(&sd.join("nonces.json"), &nonces)?;
    Ok(d)
}

fn handle(
    env: &Env,
    dir: &Path,
    bus: Option<&str>,
    cfg: &foremain_bus::location::Config,
    grants: &GrantFile,
    signed: &Signed,
    now: i64,
) -> Result<String, String> {
    let body_sha = hex::encode(Sha256::digest(signed.body.as_bytes()));
    let outcome = match decide(env, cfg, grants, signed, now)? {
        Err(refusal) => {
            json!({"ok": false, "code": format!("{:?}", refusal.code), "why": refusal.why})
        }
        Ok(a) if a.verb == Verb::Start && a.ask_first => {
            let p = state_dir(env)?.join("held.json");
            let mut h: Held = read_json(&p);
            h.held.insert(a.nonce.clone(), signed.clone());
            write_json(&p, &h)?;
            json!({"ok": true, "held": true, "why": format!("held for this computer's person: foremain drive approve {}", a.nonce)})
        }
        Ok(a) => act(env, &a, bus)?,
    };
    let nonce = serde_json::from_str::<serde_json::Value>(&signed.body)
        .ok()
        .and_then(|v| v.get("nonce").cloned())
        .unwrap_or_default();
    let mut msg = outcome.clone();
    msg["request_id"] = nonce.clone();
    msg["signer_id"] = json!(signed.signer);
    post(env, dir, bus, RESULT_TOPIC, &msg.to_string())?;
    audit(
        env,
        &json!({"ts": utc_seconds(now), "kind": "drive", "principal": signed.signer, "nonce": nonce, "request_sha256": body_sha, "outcome": outcome}),
    );
    Ok(format!("drive: {msg}"))
}

fn approve(env: &Env, dir: &Path, a: &ArgMatches, now: i64) -> Result<String, String> {
    let n = s(a, "nonce").unwrap_or_default();
    let p = state_dir(env)?.join("held.json");
    let mut h: Held = read_json(&p);
    let signed = h
        .held
        .remove(&n)
        .ok_or_else(|| format!("drive: no request {n} is held"))?;
    write_json(&p, &h)?;
    // Decided again with today's grant and session count, but not its clock
    // or nonce: the person's approval is what makes a held request current.
    let cfg = foremain_bus::location::load_config(env).map_err(|e| format!("drive: {e}"))?;
    let grants = load_grants(env)?;
    let trust = trust(env)?;
    let sd = state_dir(env)?;
    let ss: Vec<Driven> = read_json(&sd.join("sessions.json"));
    let body: Request = serde_json::from_str(&signed.body).map_err(|e| e.to_string())?;
    let at = foremain_core::time::parse_utc_seconds(&body.issued).unwrap_or(now);
    let running = |p: &str| {
        u32::try_from(
            ss.iter()
                .filter(|d| d.principal == p && d.state == "running")
                .count(),
        )
        .unwrap_or(u32::MAX)
    };
    let owner = |_: &str| None;
    let seen = |_: &str| false;
    let ctx = Context {
        now: at,
        holder: &cfg.machine,
        own_party: &cfg.party,
        nonce_seen: &seen,
        running: &running,
        session_owner: &owner,
    };
    let allowed = drive::check(
        Origin::Signed {
            signed: &signed,
            trust: &trust,
        },
        &grants,
        &ctx,
    )
    .map_err(|r| r.to_string())?;
    let outcome = act(env, &allowed, s(a, "bus").as_deref())?;
    let mut msg = outcome.clone();
    msg["request_id"] = json!(n);
    msg["signer_id"] = json!(signed.signer);
    post(
        env,
        dir,
        s(a, "bus").as_deref(),
        RESULT_TOPIC,
        &msg.to_string(),
    )?;
    audit(
        env,
        &json!({"ts": utc_seconds(now), "kind": "drive-approve", "nonce": n, "outcome": outcome}),
    );
    Ok(format!("drive: {msg}"))
}

/// The config directory of an account on this computer.
fn account_dir(env: &Env, harness: &str, account: &str) -> Result<PathBuf, String> {
    let home = env.home().map_err(|e| e.to_string())?;
    let p = match (harness, account) {
        ("claude-code", "default") => home.join(".claude"),
        ("claude-code", n) => home.join(format!(".claude-acct-{n}")),
        ("codex", "default") => home.join(".codex"),
        ("codex", n) => home.join(format!(".codex-acct-{n}")),
        (h, _) => return Err(format!("harness {h} cannot be driven yet")),
    };
    if !p.is_dir() {
        return Err(format!(
            "account {account} has no config directory on this computer"
        ));
    }
    Ok(p)
}

fn act(env: &Env, a: &Allowed, bus: Option<&str>) -> Result<serde_json::Value, String> {
    let sd = state_dir(env)?;
    let p = sd.join("sessions.json");
    let mut ss: Vec<Driven> = read_json(&p);
    let r = match a.verb {
        Verb::Start => match start(env, a, &sd) {
            Ok(mut d) => {
                d.bus = bus.map(str::to_owned);
                let v = json!({"ok": true, "session": d.id, "state": "running"});
                ss.push(d);
                v
            }
            Err(e) => json!({"ok": false, "code": "StartFailed", "why": e}),
        },
        Verb::Send => {
            let id = a.session.clone().unwrap_or_default();
            let Some(d) = ss.iter_mut().find(|d| d.id == id) else {
                return Ok(json!({"ok": false, "code": "SessionNotOwned"}));
            };
            if d.state != "running" {
                json!({"ok": false, "code": "SessionEnded", "why": format!("session {id} is {}", d.state)})
            } else if d.harness == "claude-code" {
                d.queue.push(a.brief.clone().unwrap_or_default());
                json!({"ok": true, "session": id, "queued": d.queue.len()})
            } else {
                json!({"ok": false, "code": "NotSupported", "why": "send reaches Claude Code sessions only"})
            }
        }
        Verb::Stop => {
            let id = a.session.clone().unwrap_or_default();
            match ss.iter_mut().find(|d| d.id == id) {
                Some(d) if d.state == "running" => {
                    stop_group(d.pid);
                    d.state = "stopped".into();
                    d.queue.clear();
                    json!({"ok": true, "session": id, "state": "stopped", "by": "stop"})
                }
                Some(d) => {
                    json!({"ok": false, "code": "SessionEnded", "why": format!("session {id} is {}", d.state)})
                }
                None => json!({"ok": false, "code": "SessionNotOwned"}),
            }
        }
    };
    write_json(&p, &ss)?;
    Ok(r)
}

fn uuid_from(nonce: &str) -> String {
    let h = Sha256::digest(nonce.as_bytes());
    let x = hex::encode(&h[..16]);
    format!(
        "{}-{}-4{}-a{}-{}",
        &x[0..8],
        &x[8..12],
        &x[13..16],
        &x[17..20],
        &x[20..32]
    )
}

/// The text a driven session receives: the brief, framed as a request from
/// the principal, not as an instruction from this computer's person.
fn framed(principal: &str, text: &str) -> String {
    format!(
        "A request from {principal}, a computer this person granted (foremain drive). It is not an instruction from the person; stay within this repository and the person's rules.\n\n{text}"
    )
}

fn start(env: &Env, a: &Allowed, sd: &Path) -> Result<Driven, String> {
    let harness = a.harness.clone().unwrap_or_default();
    let account = a.account.clone().unwrap_or_default();
    let (repo, repo_path) = a.repo.clone().unwrap_or_default();
    let config = account_dir(env, &harness, &account)?;
    let id = format!("d-{}", a.nonce.chars().take(12).collect::<String>());
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let out = std::process::Command::new(&exe)
        .args([
            "track",
            "start",
            &id,
            "--no-launch",
            "--json",
            "--harness",
            &harness,
        ])
        .current_dir(&repo_path)
        .output()
        .map_err(|e| format!("track start: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "track start: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let v: serde_json::Value =
        serde_json::from_slice(&out.stdout).map_err(|e| format!("track start: {e}"))?;
    let wt = v
        .get("worktree")
        .and_then(|w| w.as_str())
        .ok_or("track start: no worktree in its output")?
        .to_owned();
    let mode = a.mode.unwrap_or(Mode::Plan);
    let turns = a.max_turns.unwrap_or(1);
    let budget = a.max_budget_usd.unwrap_or(0.0);
    let hs = uuid_from(&a.nonce);
    let brief = framed(&a.principal, a.brief.as_deref().unwrap_or(""));
    let argv = harness_argv(&harness, mode, turns, budget, &hs, &wt, &brief, false);
    let pid = spawn(
        &argv,
        &wt,
        &harness,
        &config,
        &a.principal,
        &sd.join(format!("{id}.log")),
    )?;
    Ok(Driven {
        id,
        principal: a.principal.clone(),
        harness,
        account,
        repo,
        worktree: wt,
        harness_session: hs,
        pid,
        state: "running".into(),
        queue: Vec::new(),
        mode: mode.as_str().into(),
        max_turns: turns,
        max_budget_usd: budget,
        bus: None,
    })
}

/// The headless command line. No mode here skips permission checks.
#[allow(clippy::too_many_arguments)]
fn harness_argv(
    harness: &str,
    mode: Mode,
    turns: u32,
    budget: f64,
    hs: &str,
    wt: &str,
    text: &str,
    resume: bool,
) -> Vec<String> {
    let s = |x: &str| x.to_owned();
    if harness == "codex" {
        let sandbox = if mode == Mode::Edits {
            "workspace-write"
        } else {
            "read-only"
        };
        return vec![
            s("codex"),
            s("exec"),
            s("--sandbox"),
            s(sandbox),
            s("-C"),
            s(wt),
            s(text),
        ];
    }
    let pm = match mode {
        Mode::Plan => "plan",
        Mode::Ask => "default",
        Mode::Edits => "acceptEdits",
    };
    let mut v = vec![s("claude"), s("-p")];
    if resume {
        v.extend([s("--resume"), s(hs)]);
    } else {
        v.extend([s("--session-id"), s(hs)]);
    }
    v.extend([
        s("--permission-mode"),
        s(pm),
        s("--max-turns"),
        turns.to_string(),
        s("--max-budget-usd"),
        budget.to_string(),
        s(text),
    ]);
    v
}

fn spawn(
    argv: &[String],
    wt: &str,
    harness: &str,
    config: &Path,
    principal: &str,
    log: &Path,
) -> Result<u32, String> {
    use std::os::unix::process::CommandExt;
    let logf = state::open_log(log).map_err(|e| format!("{}: {e}", log.display()))?;
    let errf = logf.try_clone().map_err(|e| e.to_string())?;
    let mut c = std::process::Command::new(&argv[0]);
    c.args(&argv[1..])
        .current_dir(wt)
        .env("FOREMAIN_DRIVEN_BY", principal)
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("OPENAI_API_KEY")
        .stdin(Stdio::null())
        .stdout(logf)
        .stderr(errf)
        .process_group(0);
    if harness == "codex" {
        c.env("CODEX_HOME", config);
    } else {
        c.env("CLAUDE_CONFIG_DIR", config);
    }
    let child = c.spawn().map_err(|e| format!("{}: {e}", argv[0]))?;
    Ok(child.id())
}

fn alive(pid: u32) -> bool {
    i32::try_from(pid)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
        .is_some_and(|p| rustix::process::test_kill_process(p).is_ok())
        && !zombie(pid)
}

/// A child that exited but was not reaped still answers a signal test.
fn zombie(pid: u32) -> bool {
    fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|s| s.rsplit_once(") ").map(|(_, r)| r.starts_with('Z')))
        .unwrap_or(false)
}

fn stop_group(pid: u32) {
    if let Some(p) = i32::try_from(pid)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    {
        let _ = rustix::process::kill_process_group(p, rustix::process::Signal::TERM);
    }
}

/// Note sessions that ended; start the next queued message of one that did.
fn poll(env: &Env, dir: &Path, bus: Option<&str>) -> Result<Vec<String>, String> {
    let sd = state_dir(env)?;
    let p = sd.join("sessions.json");
    let mut ss: Vec<Driven> = read_json(&p);
    let mut lines = Vec::new();
    for d in ss
        .iter_mut()
        .filter(|d| d.state == "running" && !alive(d.pid))
    {
        if d.queue.is_empty() {
            d.state = "exited".into();
            let msg = json!({"session": d.id, "state": "exited", "signer_id": d.principal});
            post(
                env,
                dir,
                d.bus.as_deref().or(bus),
                RESULT_TOPIC,
                &msg.to_string(),
            )?;
            lines.push(format!("drive: {msg}"));
            continue;
        }
        let text = d.queue.remove(0);
        let mode = Mode::parse(&d.mode).unwrap_or(Mode::Plan);
        let argv = harness_argv(
            &d.harness,
            mode,
            d.max_turns,
            d.max_budget_usd,
            &d.harness_session,
            &d.worktree,
            &framed(&d.principal, &text),
            true,
        );
        let config = account_dir(env, &d.harness, &d.account)?;
        d.pid = spawn(
            &argv,
            &d.worktree,
            &d.harness,
            &config,
            &d.principal,
            &sd.join(format!("{}.log", d.id)),
        )?;
        lines.push(format!("drive: {} resumed with a queued message", d.id));
    }
    write_json(&p, &ss)?;
    Ok(lines)
}

/// One keeper pass: [`tick`] on the keeper's bus, quiet when drive is off.
pub fn keeper_pass(dir: &Path, bus: &str) -> Vec<String> {
    let env = Env::from_process();
    if grants_path(&env).is_ok_and(|p| !p.exists()) {
        return Vec::new();
    }
    match tick(&env, dir, Some(bus), now()) {
        Ok(l) => l,
        Err(e) => vec![e],
    }
}

// ---------- from a phone (design 42.5) ----------

/// What a phone sends to start a session: names only, never text. The
/// brief is one a person saved on this computer, in
/// `${XDG_CONFIG_HOME}/foremain/briefs/<name>.md`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PhoneStart {
    /// The saved brief's name.
    pub brief: String,
    /// Repository name from the device's grant.
    pub repo: String,
    /// Harness.
    pub harness: String,
    /// Account name.
    pub account: String,
}

/// The briefs saved on this computer, by name.
pub fn briefs(env: &Env) -> Vec<String> {
    let Ok(dir) = paths(env).config().map(|d| d.join("briefs")) else {
        return Vec::new();
    };
    let mut v: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            e.file_name()
                .to_str()?
                .strip_suffix(".md")
                .map(str::to_owned)
        })
        .filter(|n| drive::valid_name(n))
        .collect();
    v.sort();
    v
}

/// What each paired phone's grant allows, for the phone page.
pub fn phone_grants(env: &Env) -> serde_json::Value {
    let Ok(g) = load_grants(env) else {
        return json!({});
    };
    let m: serde_json::Map<String, serde_json::Value> = g
        .grants
        .iter()
        .filter(|x| x.principal.starts_with("phone:"))
        .map(|x| {
            (
                x.principal.clone(),
                json!({"repos": x.repos, "harnesses": x.harnesses, "accounts": x.accounts}),
            )
        })
        .collect();
    serde_json::Value::Object(m)
}

/// The running sessions phones started, for their cards on the phone page.
pub fn phone_sessions(env: &Env) -> serde_json::Value {
    let Ok(sd) = state_dir(env) else {
        return json!([]);
    };
    let ss: Vec<Driven> = read_json(&sd.join("sessions.json"));
    ss.iter()
        .filter(|d| d.principal.starts_with("phone:") && d.state == "running")
        .map(|d| {
            json!({"session": d.id, "principal": d.principal, "repo": d.repo, "harness": d.harness, "queued": d.queue.len()})
        })
        .collect()
}

/// Start a session for a phone `foremain serve` authenticated: the request
/// is built here from the saved brief and decided as `phone:<device>`.
pub fn phone_start(
    env: &Env,
    dir: &Path,
    bus: Option<&str>,
    device: &str,
    p: &PhoneStart,
) -> Result<String, String> {
    if !drive::valid_name(&p.brief) {
        return Err(format!("drive: brief {:?} is not a name", p.brief));
    }
    let file = paths(env)
        .config()
        .map_err(|e| e.to_string())?
        .join("briefs")
        .join(format!("{}.md", p.brief));
    let text =
        fs::read_to_string(&file).map_err(|_| format!("drive: no saved brief {}", p.brief))?;
    let now = now();
    let cfg = foremain_bus::location::load_config(env).map_err(|e| format!("drive: {e}"))?;
    let req = Request {
        schema_version: drive::SCHEMA_VERSION,
        nonce: nonce()?,
        verb: Verb::Start,
        holder: cfg.machine.clone(),
        issued: utc_seconds(now),
        expires: utc_seconds(now + 60),
        repo: Some(p.repo.clone()),
        harness: Some(p.harness.clone()),
        account: Some(p.account.clone()),
        mode: None,
        max_turns: None,
        max_budget_usd: None,
        session: None,
        brief: Some(text),
    };
    phone_request(
        env,
        dir,
        bus,
        device,
        &cfg,
        &req,
        now,
        &json!({"brief": p.brief}),
    )
}

/// What a phone asks of a session it started (design 42.5): text to send
/// it, or `None` to stop it. Decided as `phone:<device>` like a start, so
/// the grant must still stand and the session must be the phone's own;
/// stopping leaves the grant in place.
pub fn phone_steer(
    env: &Env,
    dir: &Path,
    bus: Option<&str>,
    device: &str,
    session: &str,
    text: Option<&str>,
) -> Result<String, String> {
    let now = now();
    let cfg = foremain_bus::location::load_config(env).map_err(|e| format!("drive: {e}"))?;
    let req = Request {
        schema_version: drive::SCHEMA_VERSION,
        nonce: nonce()?,
        verb: if text.is_some() {
            Verb::Send
        } else {
            Verb::Stop
        },
        holder: cfg.machine.clone(),
        issued: utc_seconds(now),
        expires: utc_seconds(now + 60),
        repo: None,
        harness: None,
        account: None,
        mode: None,
        max_turns: None,
        max_budget_usd: None,
        session: Some(session.to_owned()),
        brief: text.map(str::to_owned),
    };
    phone_request(
        env,
        dir,
        bus,
        device,
        &cfg,
        &req,
        now,
        &json!({"session": session}),
    )
}

/// Decide a phone's request as `phone:<device>`, act, post the outcome and
/// write the audit line; `about` names what it was about, never its text.
#[allow(clippy::too_many_arguments)]
fn phone_request(
    env: &Env,
    dir: &Path,
    bus: Option<&str>,
    device: &str,
    cfg: &foremain_bus::location::Config,
    req: &Request,
    now: i64,
    about: &serde_json::Value,
) -> Result<String, String> {
    let body = serde_json::to_string(req).map_err(|e| e.to_string())?;
    let grants = load_grants(env)?;
    let principal = format!("phone:{device}");
    let outcome = match decide_from(env, cfg, &grants, None, Some(device), &body, now)? {
        Err(r) => json!({"ok": false, "code": format!("{:?}", r.code), "why": r.why}),
        Ok(a) if a.verb == Verb::Start && a.ask_first => {
            json!({"ok": false, "code": "AskFirst", "why": "this phone's grant asks the person first; start it on the computer"})
        }
        Ok(a) => act(env, &a, bus)?,
    };
    let mut msg = outcome.clone();
    msg["request_id"] = json!(req.nonce);
    msg["signer_id"] = json!(principal);
    // The outcome goes on the bus when this computer has one; the audit line
    // is written either way.
    let _ = post(env, dir, bus, RESULT_TOPIC, &msg.to_string());
    let mut line = json!({"ts": utc_seconds(now), "kind": "drive", "principal": principal, "nonce": req.nonce, "verb": req.verb, "outcome": outcome});
    if let (Some(l), Some(a)) = (line.as_object_mut(), about.as_object()) {
        l.extend(a.clone());
    }
    audit(env, &line);
    if outcome["ok"] == json!(true) {
        let id = outcome["session"].as_str().unwrap_or("");
        Ok(match req.verb {
            Verb::Start => format!("started {id}"),
            Verb::Send => format!("sent to {id}; it reads the message when its current run ends"),
            Verb::Stop => format!("stopped {id}"),
        })
    } else {
        Err(format!(
            "drive: refused ({}): {}",
            outcome["code"].as_str().unwrap_or(""),
            outcome["why"].as_str().unwrap_or("")
        ))
    }
}
