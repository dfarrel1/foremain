//! `foremain bus status` and `foremain bus repair`: who is up on each bus,
//! whether each direction of each link delivers, and the repair ladder by
//! hand.
//!
//! Status reads the health files abusd writes (`foremain_core::bus::health`,
//! one per lane under `${XDG_STATE_HOME}/agent-bus/health`) and the session
//! summaries computers publish to the sessions bus (`sessions publish`). It
//! spawns nothing and opens no socket.

use std::collections::BTreeMap;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_bus::Env;
use foremain_core::bus::health::{Dir, Health, LinkView, Mode};
use foremain_core::session_view::ago;
use serde_json::{Value, json};

pub fn status_command() -> Command {
    Command::new("status")
        .about("Who is up on each bus and whether each direction of each link delivers; exit 1 when anything is degraded")
        .arg(Arg::new("bus").long("bus").value_name("NAME").help("Only this bus"))
        .arg(Arg::new("json").long("json").action(ArgAction::SetTrue).help("Print JSON"))
        .arg(Arg::new("line").long("line").action(ArgAction::SetTrue).conflicts_with("json").help("One line for a status bar: each degraded bus in red, else \"bus ok\""))
}

pub fn repair_command() -> Command {
    Command::new("repair")
        .about("Run the repair ladder by hand: restart this computer's abusd, then the other computer's over ssh, then copy missing events both ways over ssh; report what each step did")
        .arg(Arg::new("peer").long("peer").value_name("MACHINE").help("Only the link to this computer [default: every degraded link]"))
        .arg(Arg::new("host").long("host").value_name("SSH_HOST").help("ssh destination of the other computer [default: abusd.json fallback_ssh.host, then the machine name]"))
        .arg(
            Arg::new("wait")
                .long("wait")
                .value_name("SECONDS")
                .value_parser(clap::value_parser!(u64))
                .default_value("90")
                .help("How long each step waits for the link to heal"),
        )
        .arg(Arg::new("force").long("force").action(ArgAction::SetTrue).help("Run every step even when the link is live"))
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

/// Every lane's health file, internal buses first, then by name.
pub fn load(dir: &Path) -> Vec<Health> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return vec![];
    };
    let mut v: Vec<Health> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .filter_map(|p| std::fs::read(p).ok())
        .filter_map(|b| serde_json::from_slice(&b).ok())
        .collect();
    v.sort_by(|a, b| (a.ns != "internal", &a.bus, &a.ns).cmp(&(b.ns != "internal", &b.bus, &b.ns)));
    v
}

/// Whether abusd still writes the lane's file: it rewrites it every canary.
fn abusd_fresh(h: &Health, now: i64) -> bool {
    let limit = if h.schema >= 2 {
        h.degraded_after
    } else {
        h.stale_after
    };
    now - h.updated <= limit
}

/// Whether a lane needs attention: a late direction, or abusd not writing.
pub fn lane_degraded(h: &Health, now: i64) -> bool {
    !abusd_fresh(h, now) || h.degraded(now)
}

/// One short phrase for a lane, and whether it is degraded: what `foremain
/// top`, `foremain bus watch` and `foremain bus status --line` show. A late
/// direction is named with how long, and the repair under way with it.
pub fn short(h: &Health, now: i64) -> (String, bool) {
    let name = lane_name(h);
    if !abusd_fresh(h, now) {
        return (
            format!(
                "{name}: abusd not running ({} since its last write)",
                ago(now, h.updated)
            ),
            true,
        );
    }
    let mut late = vec![];
    let mut newest: Option<(String, i64)> = None;
    for l in h.links(now) {
        if let Dir::Late { since, .. } = l.from {
            late.push(format!("from {} NOT ARRIVING {}", l.peer, ago(now, since)));
        }
        if let Dir::Late { since, .. } = l.to {
            late.push(format!("to {} NOT ARRIVING {}", l.peer, ago(now, since)));
        }
        if let Dir::Ok { last } = l.from
            && newest.as_ref().is_none_or(|(_, t)| last > *t)
        {
            newest = Some((l.peer.clone(), last));
        }
    }
    if late.is_empty() {
        return match newest {
            Some((peer, t)) => (
                format!("{name}: live, last from {peer} {}", ago(now, t)),
                false,
            ),
            None if h.peers.is_empty() => (format!("{name}: no other computer"), false),
            None => (format!("{name}: waiting to hear a peer"), false),
        };
    }
    let mut s = format!("{name}: {}", late.join(", "));
    if h.mode(now) == Mode::Ssh {
        s.push_str("; carried by ssh");
    }
    if let Some(r) = &h.repair
        && now - r.at <= h.degraded_after * 2
        && r.step != "healed"
    {
        s.push_str(&format!("; repair {} {} ago", r.step, ago(now, r.at)));
    }
    (s, true)
}

/// Every lane's short phrase from the health directory.
pub fn shorts(env: &Env, now: i64) -> Vec<(String, bool)> {
    health_dir(env).map_or_else(
        |_| vec![],
        |d| load(&d).iter().map(|h| short(h, now)).collect(),
    )
}

fn lane_name(h: &Health) -> String {
    match h.ns.strip_prefix("shared/") {
        Some(space) => format!("{}@{space}", h.bus),
        None => h.bus.clone(),
    }
}

/// How one piece of a bus row is drawn: green delivering, amber slow,
/// red not arriving or broken, grey not known yet (a peer that has not
/// joined, a direction nobody reports). `Label` is the bus and peer name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Label,
    Good,
    Slow,
    Bad,
    Idle,
}

/// Between the pieces of a bus row's text.
pub const SEP: &str = " · ";

/// Text and level of each piece of one row.
pub type Row = Vec<(String, Level)>;

const NOT_JOINED: &str = "not joined yet";

/// Reconnects in an hour from which a link counts as flapping (red).
const FLAPPING: usize = 6;

/// One delivering direction: green while its last delivery is within half
/// the degraded limit, amber after that.
fn delivering(dir: &str, now: i64, last: i64, limit: i64) -> (String, Level) {
    // `dir` names both ends, "desktop → laptop", so a row read on another
    // computer's screen cannot be taken the wrong way round.
    if now - last <= limit / 2 {
        (format!("{dir} {} ago", ago(now, last)), Level::Good)
    } else {
        (format!("{dir} {} ago (slow)", ago(now, last)), Level::Slow)
    }
}

fn dir_piece(dir: &str, d: &Dir, now: i64, limit: i64) -> (String, Level) {
    match d {
        Dir::Ok { last } => delivering(dir, now, *last, limit),
        Dir::Late { since, .. } => (
            format!("{dir} NOT ARRIVING {}", ago(now, *since)),
            Level::Bad,
        ),
        Dir::Unknown(_) => (format!("{dir} unknown"), Level::Idle),
    }
}

/// The rows for one lane of a `health.v2` file: one per peer, with both
/// directions. A configured peer never heard and never seen on the link is
/// "not joined yet", in grey: waiting for it is not a bus fault.
pub fn rows(h: &Health, now: i64) -> Vec<Row> {
    let name = (lane_name(h), Level::Label);
    if !abusd_fresh(h, now) {
        return vec![vec![
            name,
            (
                format!(
                    "abusd not running ({} since its last write)",
                    ago(now, h.updated)
                ),
                Level::Bad,
            ),
        ]];
    }
    if h.peers.is_empty() {
        return vec![vec![name, ("no other computer".into(), Level::Idle)]];
    }
    let mut out = vec![];
    for l in h.links(now) {
        let p = &h.peers[&l.peer];
        let mut row = vec![name.clone(), (l.peer.clone(), Level::Label)];
        if p.last_heard().is_none() && p.appeared.is_empty() && p.up != Some(true) {
            row.push((NOT_JOINED.into(), Level::Idle));
            out.push(row);
            continue;
        }
        let from = format!("{} → {}", l.peer, h.me);
        let to = format!("{} → {}", h.me, l.peer);
        row.push(dir_piece(&from, &l.from, now, h.degraded_after));
        row.push(dir_piece(&to, &l.to, now, h.degraded_after));
        let flaps = p.reconnects(now);
        if flaps > 0 {
            row.push((
                format!("{flaps} reconnect(s) in 1h"),
                if flaps >= FLAPPING {
                    Level::Bad
                } else {
                    Level::Slow
                },
            ));
        }
        if p.drift.is_some() {
            row.push(("config drift".into(), Level::Bad));
        }
        if l.from.is_late() || l.to.is_late() {
            if h.mode(now) == Mode::Ssh {
                row.push(("carried by ssh".into(), Level::Slow));
            }
            if let Some(r) = &h.repair
                && now - r.at <= h.degraded_after * 2
                && r.step != "healed"
            {
                row.push((
                    format!("repair {} {} ago", r.step, ago(now, r.at)),
                    Level::Bad,
                ));
            }
        }
        out.push(row);
    }
    out
}

/// The rows for a version 1 health file (the agent-bus daemon): it records
/// only what arrived here, so the outgoing direction is unknown.
pub fn rows_v1(v: &Value, me: &str, now: i64) -> Vec<Row> {
    let bus = v.get("bus").and_then(Value::as_str).unwrap_or("?");
    let label = match v.get("ns").and_then(Value::as_str) {
        Some(ns) if ns != "internal" && !ns.is_empty() => {
            format!("{bus}@{}", ns.strip_prefix("shared/").unwrap_or(ns))
        }
        _ => bus.to_owned(),
    };
    let name = (label, Level::Label);
    let stale = v.get("stale_after").and_then(Value::as_i64).unwrap_or(900);
    let updated = v.get("updated").and_then(Value::as_i64).unwrap_or(0);
    if now - updated > stale {
        return vec![vec![
            name,
            (
                format!(
                    "abusd not running ({} since its last write)",
                    ago(now, updated)
                ),
                Level::Bad,
            ),
        ]];
    }
    let Some(peers) = v
        .get("peers")
        .and_then(Value::as_object)
        .filter(|p| !p.is_empty())
    else {
        return vec![vec![name, ("no other computer".into(), Level::Idle)]];
    };
    peers
        .iter()
        .map(|(peer, p)| {
            let mut row = vec![name.clone(), (peer.clone(), Level::Label)];
            let last = ["last_event", "last_canary"]
                .iter()
                .filter_map(|k| p.get(*k).and_then(Value::as_i64))
                .max();
            let from = format!("{peer} → {me}");
            let to = (format!("{me} → {peer} unknown"), Level::Idle);
            let started = v.get("started").and_then(Value::as_i64);
            match last {
                None if started.is_none_or(|s| now - s <= stale) => {
                    row.push((NOT_JOINED.into(), Level::Idle));
                }
                // Nothing since the daemon started: what came before its
                // restart says nothing about the link now.
                Some(t)
                    if started.is_some_and(|s| t < s) && now - started.unwrap_or(0) <= stale =>
                {
                    row.push((
                        format!(
                            "{from} nothing since abusd start {} ago",
                            ago(now, started.unwrap_or(0))
                        ),
                        Level::Idle,
                    ));
                    row.push(to);
                }
                None => {
                    row.push((
                        format!("{from} NOT ARRIVING {}", ago(now, started.unwrap_or(now))),
                        Level::Bad,
                    ));
                    row.push(to);
                }
                Some(t) if now - t > stale => {
                    row.push((format!("{from} NOT ARRIVING {}", ago(now, t)), Level::Bad));
                    row.push(to);
                }
                Some(t) => {
                    row.push(delivering(&from, now, t, stale));
                    row.push(to);
                }
            }
            if p.get("drift")
                .is_some_and(|d| !d.is_null() && d != &Value::Bool(false))
            {
                row.push(("config drift".into(), Level::Bad));
            }
            row
        })
        .collect()
}

/// A row as one line of text, for `sessions --json`, `serve` and other
/// computers' `top`: the pieces joined by [`SEP`], prefixed `WARN ` when a
/// piece is red.
pub fn row_line(row: &Row) -> String {
    let text = row
        .iter()
        .map(|(t, _)| t.as_str())
        .collect::<Vec<_>>()
        .join(SEP);
    if row.iter().any(|(_, l)| *l == Level::Bad) {
        format!("WARN {text}")
    } else {
        text
    }
}

/// The pieces of a line [`row_line`] wrote, with their levels, so another
/// computer's rows draw in the same colours. A line from an older foremain
/// (no [`SEP`]) is one piece, red when it starts `WARN`.
pub fn parse_line(line: &str) -> Row {
    let warn = line.starts_with("WARN ");
    let text = line.strip_prefix("WARN ").unwrap_or(line);
    if !text.contains(SEP) {
        let text = text.strip_prefix("bus ").unwrap_or(text);
        let level = if warn { Level::Bad } else { Level::Label };
        return vec![(text.to_owned(), level)];
    }
    text.split(SEP)
        .enumerate()
        .map(|(i, piece)| {
            let level = if i < 2 && !is_state(piece) {
                Level::Label
            } else {
                piece_level(piece)
            };
            (piece.to_owned(), level)
        })
        .collect()
}

fn is_state(piece: &str) -> bool {
    piece == NOT_JOINED || piece == "no other computer" || piece.starts_with("abusd not running")
}

fn piece_level(piece: &str) -> Level {
    if piece.contains("NOT ARRIVING")
        || piece.starts_with("abusd not running")
        || piece == "config drift"
        || piece.starts_with("repair ")
    {
        Level::Bad
    } else if let Some(n) = piece.strip_suffix(" reconnect(s) in 1h") {
        if n.parse::<usize>().is_ok_and(|n| n >= FLAPPING) {
            Level::Bad
        } else {
            Level::Slow
        }
    } else if piece.ends_with("(slow)") || piece == "carried by ssh" {
        Level::Slow
    } else if piece == NOT_JOINED
        || piece.ends_with(" unknown")
        || piece.contains(" nothing since abusd start ")
        || piece == "no other computer"
    {
        Level::Idle
    } else {
        Level::Good
    }
}

/// Colours a degraded piece red on a terminal.
#[derive(Debug, Clone, Copy)]
pub struct Paint(pub bool);

impl Paint {
    fn red(self, s: &str) -> String {
        if self.0 {
            format!("\x1b[31;1m{s}\x1b[0m")
        } else {
            s.to_owned()
        }
    }
}

/// The words for one direction. `from` reads "from <peer>", `to` "to <peer>".
pub fn dir_words(d: &Dir, peer: &str, me: &str, to: bool, now: i64) -> (String, bool) {
    match d {
        Dir::Ok { last } if to => (
            format!("arriving; {peer} heard {me} {} ago", ago(now, *last)),
            false,
        ),
        Dir::Ok { last } => (format!("delivering; last {} ago", ago(now, *last)), false),
        Dir::Late { since, .. } if to => (
            format!(
                "NOT ARRIVING for {} ({peer}'s own report)",
                ago(now, *since)
            ),
            true,
        ),
        Dir::Late { last: None, since } => {
            (format!("NOTHING received for {}", ago(now, *since)), true)
        }
        Dir::Late { since, .. } => (format!("NOT ARRIVING for {}", ago(now, *since)), true),
        Dir::Unknown(why) => (format!("unknown: {why}"), false),
    }
}

/// The status lines of one lane.
pub fn lane_lines(
    h: &Health,
    now: i64,
    sessions: &BTreeMap<String, usize>,
    parties: &BTreeMap<String, String>,
    paint: Paint,
) -> Vec<String> {
    let mut out = vec![];
    let fresh = abusd_fresh(h, now);
    let mode = h.mode(now);
    let reconnects: usize = h.peers.values().map(|p| p.reconnects(now)).sum();
    let link = match (fresh, mode) {
        (false, _) => paint.red(&format!(
            "abusd NOT RUNNING here (health file last written {} ago)",
            ago(now, h.updated)
        )),
        (true, Mode::Live) => "link live".to_owned(),
        (true, Mode::Ssh) => paint.red("link DEGRADED; carried by ssh fallback"),
        (true, Mode::Off) => paint.red("link DEGRADED; nothing carries the late direction"),
    };
    out.push(format!(
        "bus {} · {link} · {reconnects} reconnect(s) in the last hour",
        lane_name(h)
    ));
    let count = |m: &str| {
        sessions
            .get(m)
            .map_or_else(|| "sessions ?".into(), |n| format!("{n} session(s)"))
    };
    out.push(format!(
        "  {:<12} this computer   abusd {}   {}",
        h.me,
        if fresh { "running" } else { "NOT RUNNING" },
        count(&h.me)
    ));
    for LinkView { peer, from, to } in h.links(now) {
        let p = &h.peers[&peer];
        let up = match (p.up, &from) {
            (Some(true), _) | (None, Dir::Ok { .. }) => "up".to_owned(),
            (Some(false), _) => paint.red("down"),
            (None, _) => "unknown".to_owned(),
        };
        let party = parties
            .get(&peer)
            .map_or(String::new(), |p| format!("party {p}"));
        out.push(format!(
            "  {peer:<12} {party:<15} {up:<4}   {}",
            count(&peer)
        ));
        let (fw, fl) = dir_words(&from, &peer, &h.me, false, now);
        let (tw, tl) = dir_words(&to, &peer, &h.me, true, now);
        out.push(format!(
            "      from {peer:<10} {}",
            if fl { paint.red(&fw) } else { fw }
        ));
        out.push(format!(
            "      to   {peer:<10} {}",
            if tl { paint.red(&tw) } else { tw }
        ));
        if let Some(d) = &p.drift {
            out.push(format!("      drift          {d}"));
        }
    }
    if let Some(r) = &h.repair
        && now - r.at <= 3600
    {
        let what = if r.detail.is_empty() {
            r.step.clone()
        } else {
            format!("{}: {}", r.step, r.detail)
        };
        let repair_line = format!("      repair         {what} ({} ago)", ago(now, r.at));
        out.push(if h.degraded(now) {
            paint.red(&repair_line)
        } else {
            repair_line
        });
    }
    if let Some(f) = &h.fallback
        && h.degraded(now)
    {
        out.push(match &f.error {
            None => format!(
                "      ssh fallback   to {} {} ago: pulled {}, pushed {}",
                f.host,
                ago(now, f.at),
                f.pulled,
                f.pushed
            ),
            Some(e) => paint.red(&format!(
                "      ssh fallback   to {} FAILED {} ago: {e}",
                f.host,
                ago(now, f.at)
            )),
        });
    }
    out
}

fn dir_json(d: &Dir) -> Value {
    match d {
        Dir::Ok { last } => json!({"state": "ok", "last": last}),
        Dir::Late { last, since } => json!({"state": "late", "last": last, "since": since}),
        Dir::Unknown(why) => json!({"state": "unknown", "why": why}),
    }
}

/// The JSON of one lane, for `--json`.
pub fn lane_json(
    h: &Health,
    now: i64,
    sessions: &BTreeMap<String, usize>,
    parties: &BTreeMap<String, String>,
) -> Value {
    let peers: Vec<Value> = h
        .links(now)
        .into_iter()
        .map(|l| {
            let p = &h.peers[&l.peer];
            json!({
                "machine": l.peer,
                "party": parties.get(&l.peer),
                "up": p.up,
                "sessions": sessions.get(&l.peer),
                "reconnects_last_hour": p.reconnects(now),
                "from": dir_json(&l.from),
                "to": dir_json(&l.to),
                "drift": p.drift,
            })
        })
        .collect();
    json!({
        "bus": h.bus,
        "ns": h.ns,
        "me": h.me,
        "abusd_running": abusd_fresh(h, now),
        "mode": h.mode(now).word(),
        "degraded": lane_degraded(h, now),
        "sessions": sessions.get(&h.me),
        "peers": peers,
        "repair": h.repair,
        "fallback": h.fallback,
    })
}

fn health_dir(env: &Env) -> Result<PathBuf> {
    Ok(env.state_dir()?.join("health"))
}

/// Machine -> party, from trust.json.
fn parties(env: &Env) -> BTreeMap<String, String> {
    let Ok(dir) = env.config_dir() else {
        return BTreeMap::new();
    };
    std::fs::read_to_string(dir.join("trust.json"))
        .ok()
        .and_then(|t| foremain_core::bus::Trust::parse(&t).ok())
        .map_or_else(BTreeMap::new, |t| {
            t.keys.into_values().map(|e| (e.machine, e.party)).collect()
        })
}

/// Live sessions per machine: this computer's from its own registry, the
/// others' from what they published to the sessions bus in the last 40
/// minutes.
fn sessions() -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    let Ok(ctx) = crate::sessions::ctx::Ctx::from_process() else {
        return out;
    };
    out.insert(
        ctx.machine.clone(),
        crate::sessions::collect::snapshot(&ctx).len(),
    );
    if let Some(bus) = ctx.config.bus.clone() {
        for r in crate::sessions::recover::published_rows(&ctx, &bus) {
            *out.entry(r.machine).or_insert(0) += 1;
        }
    }
    out
}

/// `foremain bus status`.
pub fn run_status(env: &Env, m: &ArgMatches) -> ExitCode {
    let dir = match health_dir(env) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("foremain bus status: {e:#}");
            return ExitCode::from(2);
        }
    };
    let now = now();
    let only = m.get_one::<String>("bus");
    let lanes: Vec<Health> = load(&dir)
        .into_iter()
        .filter(|h| only.is_none_or(|b| *b == h.bus))
        .collect();
    let sessions = sessions();
    let parties = parties(env);
    let degraded = lanes.is_empty() || lanes.iter().any(|h| lane_degraded(h, now));
    if m.get_flag("line") {
        let paint =
            Paint(std::io::stdout().is_terminal() || std::env::var_os("FOREMAIN_COLOR").is_some());
        let bad: Vec<String> = lanes
            .iter()
            .map(|h| short(h, now))
            .filter(|(_, d)| *d)
            .map(|(t, _)| paint.red(&format!("bus {t}")))
            .collect();
        if lanes.is_empty() {
            println!("{}", paint.red("bus: no health (abusd not installed?)"));
        } else if bad.is_empty() {
            println!("bus ok");
        } else {
            println!("{}", bad.join("  "));
        }
    } else if m.get_flag("json") {
        let v = json!({
            "degraded": degraded,
            "health_dir": dir,
            "lanes": lanes.iter().map(|h| lane_json(h, now, &sessions, &parties)).collect::<Vec<_>>(),
        });
        println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
    } else if lanes.is_empty() {
        println!(
            "no bus health here: abusd has written nothing to {} (is it installed? foremain bus service status)",
            dir.display()
        );
    } else {
        let paint = Paint(std::io::stdout().is_terminal());
        for h in &lanes {
            for l in lane_lines(h, now, &sessions, &parties, paint) {
                println!("{l}");
            }
        }
    }
    if degraded {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// The ssh destination of the other computer: `--host`, then abusd.json's
/// `fallback_ssh.host`, then the machine name.
fn ssh_host(env: &Env, peer: &str, given: Option<&String>) -> String {
    if let Some(h) = given {
        return h.clone();
    }
    env.config_dir()
        .ok()
        .and_then(|d| std::fs::read(d.join("abusd.json")).ok())
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v["fallback_ssh"]["host"].as_str().map(str::to_owned))
        .unwrap_or_else(|| peer.to_owned())
}

/// Restarts whichever abusd user unit is installed, on this computer or (as
/// a shell command run over ssh) on another: the foremain unit or the
/// agent-bus one, whatever its name.
pub const RESTART_SCRIPT: &str = r#"for f in "${XDG_CONFIG_HOME:-$HOME/.config}"/systemd/user/*abusd*.service; do [ -e "$f" ] || continue; u=$(basename "$f"); systemctl --user restart "$u" && echo "restarted $u (systemd)" && exit 0; done; for f in "$HOME"/Library/LaunchAgents/*abusd*.plist; do [ -e "$f" ] || continue; l=$(basename "$f" .plist); launchctl kickstart -k "gui/$(id -u)/$l" && echo "restarted $l (launchd)" && exit 0; done; echo "no abusd unit installed" >&2; exit 1"#;

fn restart_local() -> Result<String> {
    let o = std::process::Command::new("sh")
        .args(["-c", RESTART_SCRIPT])
        .output()?;
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).trim().to_owned())
    } else {
        Err(anyhow!("{}", String::from_utf8_lossy(&o.stderr).trim()))
    }
}

fn restart_remote(host: &str) -> Result<String> {
    let out = foremain_bus::syncssh::remote_run(
        &foremain_bus::syncssh::ssh_program(),
        host,
        RESTART_SCRIPT,
        None,
    )?;
    Ok(String::from_utf8_lossy(&out).trim().to_owned())
}

/// Waits up to `wait` for every lane's link to `peer` to deliver both ways.
fn healed(dir: &Path, peer: &str, wait: Duration) -> bool {
    let start = Instant::now();
    loop {
        let now = now();
        let lanes = load(dir);
        let ok = !lanes.is_empty()
            && lanes
                .iter()
                .filter(|h| h.peers.contains_key(peer))
                .all(|h| {
                    abusd_fresh(h, now)
                        && h.links(now)
                            .iter()
                            .filter(|l| l.peer == peer)
                            .all(|l| matches!(l.from, Dir::Ok { .. }) && !l.to.is_late())
                });
        if ok {
            return true;
        }
        if start.elapsed() >= wait {
            return false;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

/// `foremain bus repair`.
pub fn run_repair(env: &Env, m: &ArgMatches) -> ExitCode {
    match repair(env, m) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("foremain bus repair: {e:#}");
            ExitCode::from(2)
        }
    }
}

fn repair(env: &Env, m: &ArgMatches) -> Result<bool> {
    let dir = health_dir(env)?;
    let now = now();
    let lanes = load(&dir);
    let wait = Duration::from_secs(*m.get_one::<u64>("wait").unwrap_or(&90));
    let force = m.get_flag("force");
    let mut peers: Vec<String> = match m.get_one::<String>("peer") {
        Some(p) => vec![p.clone()],
        None => lanes
            .iter()
            .flat_map(|h| {
                h.links(now)
                    .into_iter()
                    .filter(|l| force || !abusd_fresh(h, now) || l.from.is_late() || l.to.is_late())
                    .map(|l| l.peer)
            })
            .collect(),
    };
    peers.sort();
    peers.dedup();
    if peers.is_empty() {
        if lanes.is_empty() {
            println!("no bus health here; restarting this computer's abusd");
            println!(
                "step 1 restart here: {}",
                restart_local().unwrap_or_else(|e| format!("failed: {e:#}"))
            );
            return Ok(healed_any(&dir, wait));
        }
        println!("every link is live; nothing to repair (--force runs the steps anyway)");
        return Ok(true);
    }
    let mut all_ok = true;
    for peer in &peers {
        let host = ssh_host(env, peer, m.get_one::<String>("host"));
        println!("link to {peer} (ssh {host}):");
        println!(
            "  step 1 redial: restart abusd here: {}",
            restart_local().unwrap_or_else(|e| format!("failed: {e:#}"))
        );
        if healed(&dir, peer, wait) && !force {
            println!("  healed after step 1");
            continue;
        }
        println!(
            "  step 2 drop the other side's session: restart abusd on {host}: {}",
            restart_remote(&host).unwrap_or_else(|e| format!("failed: {e:#}"))
        );
        if healed(&dir, peer, wait) && !force {
            println!("  healed after step 2");
            continue;
        }
        let local_buses: Vec<String> = load(&dir)
            .into_iter()
            .filter(|h| h.ns == "internal" && h.peers.contains_key(peer))
            .map(|h| h.bus)
            .collect();
        for bus in local_buses {
            let legacy = foremain_bus::location::load_config(env).is_ok_and(|c| c.legacy);
            let r = foremain_bus::file::Layout::new(env, &bus, legacy)
                .and_then(|l| l.real_file("internal"))
                .and_then(|local| {
                    foremain_bus::syncssh::sync_ssh(
                        &foremain_bus::syncssh::ssh_program(),
                        &local,
                        &bus,
                        &host,
                        &foremain_bus::syncssh::default_remote_file(&bus),
                        now,
                    )
                });
            match r {
                Ok(r) => println!(
                    "  step 3 copy over ssh, bus {bus}: pulled {}, pushed {}",
                    r.pulled, r.pushed
                ),
                Err(e) => println!("  step 3 copy over ssh, bus {bus}: failed: {e:#}"),
            }
        }
        let ok = healed(&dir, peer, wait);
        println!(
            "  {}",
            if ok {
                "healed".to_owned()
            } else {
                format!(
                    "NOT healed after every step; events cross only by ssh copy (foremain bus repair --peer {peer} again, or fallback_ssh in abusd.json)"
                )
            }
        );
        all_ok &= ok;
    }
    Ok(all_ok)
}

fn healed_any(dir: &Path, wait: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < wait {
        let now = now();
        let lanes = load(dir);
        if !lanes.is_empty() && lanes.iter().all(|h| !lane_degraded(h, now)) {
            return true;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use foremain_core::bus::health::{Canary, Fallback, Heard};

    fn canary(machine: &str, ts: i64) -> Canary {
        Canary {
            machine: machine.into(),
            party: "p".into(),
            ts,
            buses: vec![],
            trust_hash: "t".into(),
        }
    }

    fn report(of: &str, last: i64) -> BTreeMap<String, Heard> {
        BTreeMap::from([(
            of.to_string(),
            Heard {
                last,
                last_event: None,
            },
        )])
    }

    /// The 4 Dec screen on the laptop: from the desktop delivers, to the
    /// desktop does not, the ssh fallback carries it.
    #[test]
    fn a_row_line_reads_back_with_its_colours() {
        let row: Row = vec![
            ("ops".into(), Level::Label),
            ("desktop".into(), Level::Label),
            ("from 6m ago (slow)".into(), Level::Slow),
            ("to NOT ARRIVING 18m".into(), Level::Bad),
            ("repair redial 10s ago".into(), Level::Bad),
            ("2 reconnect(s) in 1h".into(), Level::Slow),
            ("9 reconnect(s) in 1h".into(), Level::Bad),
            (
                "desktop → laptop nothing since abusd start 1m ago".into(),
                Level::Idle,
            ),
        ];
        let line = row_line(&row);
        assert!(line.starts_with("WARN ops · desktop"), "{line}");
        assert_eq!(parse_line(&line), row);
        let idle: Row = vec![
            ("ops".into(), Level::Label),
            ("cloud".into(), Level::Label),
            ("not joined yet".into(), Level::Idle),
        ];
        assert_eq!(parse_line(&row_line(&idle)), idle);
        let down: Row = vec![
            ("ops".into(), Level::Label),
            (
                "abusd not running (20m since its last write)".into(),
                Level::Bad,
            ),
        ];
        assert_eq!(parse_line(&row_line(&down)), down);
        assert_eq!(
            parse_line("WARN bus ops: last from x 28s (y never heard)"),
            vec![("ops: last from x 28s (y never heard)".into(), Level::Bad)]
        );
    }

    #[test]
    fn the_4_dec_outage_reads_plainly() {
        let mut h = Health::new("ops", "internal", "laptop", 0, &["desktop".into()]);
        h.dials = true;
        h.presence("desktop", true, 5);
        let t = 18 * 60 + 100;
        h.canary(
            &canary("desktop", t),
            Some(&report("laptop", 100)),
            t,
            (&[], "t"),
        );
        h.fallback = Some(Fallback {
            host: "desktop".into(),
            at: t - 40,
            pulled: 0,
            pushed: 12,
            error: None,
        });
        h.updated = t;
        let sessions = BTreeMap::from([("laptop".into(), 6), ("desktop".into(), 4)]);
        let parties = BTreeMap::from([("desktop".into(), "p1".into())]);
        let text = lane_lines(&h, t, &sessions, &parties, Paint(false)).join("\n");
        assert!(
            text.contains("bus ops · link DEGRADED; carried by ssh fallback"),
            "{text}"
        );
        assert!(
            text.contains("laptop       this computer   abusd running   6 session(s)"),
            "{text}"
        );
        assert!(
            text.contains("from desktop    delivering; last 0s ago"),
            "{text}"
        );
        assert!(
            text.contains("to   desktop    NOT ARRIVING for 18m (desktop's own report)"),
            "{text}"
        );
        assert!(
            text.contains("ssh fallback   to desktop 40s ago: pulled 0, pushed 12"),
            "{text}"
        );
        assert!(lane_degraded(&h, t));
        let v = lane_json(&h, t, &sessions, &parties);
        assert_eq!(v["mode"], "ssh fallback");
        assert_eq!(v["peers"][0]["to"]["state"], "late");
        assert_eq!(v["peers"][0]["from"]["state"], "ok");
        // Red on a terminal.
        let red = lane_lines(&h, t, &sessions, &parties, Paint(true)).join("\n");
        assert!(red.contains("\x1b[31;1mNOT ARRIVING"), "{red}");
    }

    #[test]
    fn the_short_phrase_names_the_late_direction_and_the_repair() {
        let mut h = Health::new("ops", "internal", "laptop", 0, &["desktop".into()]);
        h.dials = true;
        let t = 18 * 60 + 100;
        h.canary(
            &canary("desktop", t),
            Some(&report("laptop", 100)),
            t,
            (&[], "t"),
        );
        h.updated = t;
        h.repair = Some(foremain_core::bus::health::Repair {
            step: "redial".into(),
            peer: "desktop".into(),
            at: t - 120,
            detail: String::new(),
        });
        assert_eq!(
            short(&h, t),
            (
                "ops: to desktop NOT ARRIVING 18m; repair redial 2m ago".into(),
                true
            )
        );
        h.canary(
            &canary("desktop", t + 5),
            Some(&report("laptop", t + 4)),
            t + 5,
            (&[], "t"),
        );
        h.updated = t + 5;
        assert_eq!(
            short(&h, t + 5),
            ("ops: live, last from desktop 0s".into(), false)
        );
    }

    #[test]
    fn a_live_link_and_a_stopped_daemon() {
        let mut h = Health::new("ops", "internal", "laptop", 0, &["desktop".into()]);
        h.canary(
            &canary("desktop", 100),
            Some(&report("laptop", 95)),
            100,
            (&[], "t"),
        );
        h.updated = 100;
        let none: BTreeMap<String, usize> = BTreeMap::new();
        let nobody: BTreeMap<String, String> = BTreeMap::new();
        let text = lane_lines(&h, 110, &none, &nobody, Paint(false)).join("\n");
        assert!(text.contains("link live"), "{text}");
        assert!(
            text.contains("to   desktop    arriving; desktop heard laptop 15s ago"),
            "{text}"
        );
        assert!(!lane_degraded(&h, 110));
        let later = 100 + h.degraded_after + 1;
        let text = lane_lines(&h, later, &none, &nobody, Paint(false)).join("\n");
        assert!(text.contains("abusd NOT RUNNING here"), "{text}");
        assert!(lane_degraded(&h, later));
    }
}
