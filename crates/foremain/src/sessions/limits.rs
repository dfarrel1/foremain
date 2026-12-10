//! Limit recovery in the keeper (design 31.3).
//!
//! Each pass reads the pane of every live Claude Code session (tmux or
//! iTerm2), finds the ones stopped at a usage limit, plans with
//! [`foremain_core::capacity::plan`], and acts: resume the session under
//! another account directory, or ask the person once to sign in to another
//! account and then continue each stopped session. Every key goes through
//! [`capacity::keys_are_free`]; a sequence it refuses is not sent.
//! On only when `capacity.policy` in the user config lists `recover-limits`
//! (moves before the limit: `balance-accounts`).

use std::collections::BTreeMap;
use std::time::Duration;

use foremain_core::capacity::{self, Action, Key, Lane, LimitStop, Policy, Room, SignIn};
use serde::{Deserialize, Serialize};

use super::accounts::Cache;

/// A terminal pane holding a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pane {
    /// The terminal's id for it (tmux `%3`, an iTerm2 session id).
    pub id: String,
    /// Its terminal device (`/dev/ttys005`, `/dev/pts/3`).
    pub tty: String,
}

/// Reading and writing panes; tests use a fake.
pub trait Panes {
    /// Every pane.
    fn list(&self) -> Vec<Pane>;
    /// Its visible text.
    fn text(&self, id: &str) -> String;
    /// The command in its foreground (`claude`, `bash`), where known.
    fn foreground(&self, id: &str) -> Option<String>;
    /// Send one key.
    fn send(&self, id: &str, key: &Key) -> Result<(), String>;
}

/// Send `keys`, or nothing when [`capacity::keys_are_free`] refuses them.
pub fn send_checked(p: &dyn Panes, id: &str, keys: &[Key]) -> Result<(), String> {
    if !capacity::keys_are_free(keys) {
        return Err("refused: the keys could choose a paid option".into());
    }
    for k in keys {
        p.send(id, k)?;
    }
    Ok(())
}

/// A live session as the keeper sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Live {
    /// Session id.
    pub session_id: String,
    /// Its terminal device.
    pub tty: String,
    /// The account (config directory name).
    pub account: String,
    /// It is working now.
    pub busy: bool,
}

/// What the keeper remembers between passes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Memo {
    /// Session id to the last time it was acted on (Unix seconds).
    pub acted: BTreeMap<String, i64>,
    /// Account to the last time a sign-in ask was raised for it.
    pub asked: BTreeMap<String, i64>,
    /// Sessions found stopped in the last pass, with the stop and where it
    /// was read (`pane` or `transcript`).
    #[serde(default)]
    pub stopped: BTreeMap<String, (LimitStop, String)>,
    /// Session to the reset of the stop last reported from its transcript,
    /// so a session no pane shows is reported once per stop.
    #[serde(default)]
    pub reported: BTreeMap<String, String>,
}

/// Seconds before the same session is acted on again.
pub const ACT_AGAIN_SECS: i64 = 600;
/// Seconds before the same account's sign-in ask is raised again.
pub const ASK_AGAIN_SECS: i64 = 6 * 3600;

/// One thing a pass did, for the bus and the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Done {
    /// A session continued on the signed-in account.
    Continued(String),
    /// A session resumed or moved to another account.
    Resumed {
        /// Session id.
        session_id: String,
        /// From.
        from: String,
        /// To.
        to: String,
    },
    /// A sign-in ask is wanted for a full account.
    Ask {
        /// The full account.
        from: String,
        /// Sessions waiting.
        waiting: Vec<String>,
    },
    /// A session stopped with nowhere to go.
    Waiting(String, String),
    /// Something failed.
    Failed(String, String),
    /// Stopped at a limit (read from its transcript) in a terminal the
    /// keeper cannot read or type into.
    Unreachable(String, String),
}

/// The account rooms from an accounts cache and the live sessions.
pub fn rooms(cache: &Cache, live: &[Live]) -> Vec<Room> {
    cache
        .accounts
        .iter()
        .filter(|a| a.harness == "claude-code" && !a.name.is_empty())
        .map(|a| Room {
            name: a.name.clone(),
            dir: a.home.clone(),
            used_percent: (a.usage_at > 0).then(|| {
                a.limits
                    .iter()
                    .filter_map(|l| l.used_percent)
                    .fold(0.0, f64::max)
            }),
            maxed: a.maxed(),
            sessions: live.iter().filter(|l| l.account == a.name).count(),
        })
        .collect()
}

/// Whether the shared sign-in has room: the default account's usage was
/// read for the account signed in now and no limit is used up.
pub fn signed_in_has_room(rooms: &[Room], policy: &Policy) -> bool {
    rooms
        .iter()
        .find(|r| r.name == "default")
        .is_some_and(|r| !r.maxed && r.used_percent.is_some_and(|u| u < policy.ceiling))
}

/// Settings for one pass.
#[derive(Debug, Clone, Copy)]
pub struct Opts {
    /// The machine's sign-in kind.
    pub sign_in: SignIn,
    /// Thresholds.
    pub policy: Policy,
    /// Moves before the limit are allowed (`balance-accounts`).
    pub balance: bool,
    /// Now, Unix seconds.
    pub now: i64,
    /// How long to wait for a client to exit, and for a resumed one to start.
    pub settle: Duration,
}

fn wait_for_shell(p: &dyn Panes, id: &str, settle: Duration) -> bool {
    let step = Duration::from_millis(500);
    let mut waited = Duration::ZERO;
    loop {
        if p.foreground(id)
            .is_some_and(|c| c != "claude" && c != "node")
        {
            return true;
        }
        if waited >= settle {
            return false;
        }
        std::thread::sleep(step);
        waited += step;
    }
}

fn resume(
    p: &dyn Panes,
    id: &str,
    at_menu: bool,
    to_dir: &str,
    default_dir: bool,
    sid: &str,
    o: &Opts,
) -> Result<(), String> {
    send_checked(p, id, &capacity::exit_keys(at_menu))?;
    if !wait_for_shell(p, id, o.settle) {
        return Err("the client did not exit; left as it is".into());
    }
    send_checked(
        p,
        id,
        &[
            Key::Text(capacity::resume_line(to_dir, sid, default_dir)),
            Key::Enter,
        ],
    )?;
    std::thread::sleep(o.settle);
    send_checked(p, id, &capacity::continue_keys(false))
}

/// One pass: read panes, plan, act. Returns what was done; `memo` keeps a
/// session from being acted on twice within [`ACT_AGAIN_SECS`].
pub fn pass(p: &dyn Panes, live: &[Live], rooms: &[Room], memo: &mut Memo, o: &Opts) -> Vec<Done> {
    let panes = p.list();
    let pane_of = |l: &Live| panes.iter().find(|x| x.tty == l.tty).map(|x| x.id.clone());
    let mut lanes = Vec::new();
    let mut ids: BTreeMap<String, (String, bool)> = BTreeMap::new();
    memo.stopped.clear();
    for l in live {
        let Some(id) = pane_of(l) else { continue };
        let stop = capacity::detect(&p.text(&id));
        if let Some(st) = &stop {
            memo.stopped
                .insert(l.session_id.clone(), (st.clone(), "pane".into()));
        }
        if stop.is_none() && (!o.balance || l.busy) {
            continue;
        }
        ids.insert(
            l.session_id.clone(),
            (id, stop.as_ref().is_some_and(|s| s.menu)),
        );
        lanes.push(Lane {
            session_id: l.session_id.clone(),
            account: l.account.clone(),
            stop,
            lead: false,
        });
    }
    let has_room = signed_in_has_room(rooms, &o.policy);
    let mut out = Vec::new();
    for a in capacity::plan(&lanes, rooms, o.sign_in, has_room, &o.policy) {
        let sid = match &a {
            Action::Resume { session_id, .. }
            | Action::Move { session_id, .. }
            | Action::Continue { session_id }
            | Action::Wait { session_id, .. } => Some(session_id.clone()),
            Action::AskSignIn { .. } => None,
        };
        if let Some(s) = &sid
            && memo
                .acted
                .get(s)
                .is_some_and(|t| o.now - t < ACT_AGAIN_SECS)
        {
            continue;
        }
        match a {
            Action::Continue { session_id } => {
                let (id, menu) = ids[&session_id].clone();
                memo.acted.insert(session_id.clone(), o.now);
                match send_checked(p, &id, &capacity::continue_keys(menu)) {
                    Ok(()) => out.push(Done::Continued(session_id)),
                    Err(e) => out.push(Done::Failed(session_id, e)),
                }
            }
            Action::Resume {
                session_id,
                from,
                to,
                to_dir,
            }
            | Action::Move {
                session_id,
                from,
                to,
                to_dir,
            } => {
                let (id, menu) = ids[&session_id].clone();
                memo.acted.insert(session_id.clone(), o.now);
                match resume(p, &id, menu, &to_dir, to == "default", &session_id, o) {
                    Ok(()) => out.push(Done::Resumed {
                        session_id,
                        from,
                        to,
                    }),
                    Err(e) => out.push(Done::Failed(session_id, e)),
                }
            }
            Action::AskSignIn { from, waiting } => {
                if memo
                    .asked
                    .get(&from)
                    .is_some_and(|t| o.now - t < ASK_AGAIN_SECS)
                {
                    continue;
                }
                memo.asked.insert(from.clone(), o.now);
                out.push(Done::Ask { from, waiting });
            }
            Action::Wait { session_id, why } => {
                memo.acted.insert(session_id.clone(), o.now);
                out.push(Done::Waiting(session_id, why));
            }
        }
    }
    out
}

/// The bus line for what a pass did.
pub fn line(machine: &str, d: &Done) -> String {
    let short = |s: &str| s.chars().take(8).collect::<String>();
    match d {
        Done::Continued(s) => format!(
            "limit recovery on {machine}: session {} continued on the signed-in account",
            short(s)
        ),
        Done::Resumed {
            session_id,
            from,
            to,
        } => format!(
            "limit recovery on {machine}: session {} moved from account {from} to {to} and continued",
            short(session_id)
        ),
        Done::Ask { from, waiting } => format!(
            "limit recovery on {machine}: account {from} is full and {} session(s) wait; sign in to another account (/login) and the keeper continues them",
            waiting.len()
        ),
        Done::Waiting(s, why) => format!(
            "limit recovery on {machine}: session {} waits for its reset: {why}",
            short(s)
        ),
        Done::Failed(s, e) => format!(
            "limit recovery on {machine}: session {} not recovered: {e}",
            short(s)
        ),
        Done::Unreachable(s, limit) => format!(
            "limit recovery on {machine}: session {} stopped at its {limit} (read from its transcript) in a terminal the keeper cannot type into; resume it by hand: foremain sessions open {s}",
            short(s)
        ),
    }
}

/// A Claude Code transcript's tail says the session is stopped at a limit:
/// its last assistant record is the harness's limit notice (a `<synthetic>`
/// message), with no model call after it.
pub fn transcript_stop(tail: &str) -> Option<LimitStop> {
    for line in tail.lines().rev() {
        if !line.contains("\"assistant\"") {
            continue;
        }
        let Ok(rec) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if rec.get("type").and_then(serde_json::Value::as_str) != Some("assistant") {
            continue;
        }
        let msg = rec.get("message")?;
        if msg.get("model").and_then(serde_json::Value::as_str) != Some("<synthetic>") {
            return None;
        }
        let text = msg
            .get("content")
            .and_then(serde_json::Value::as_array)
            .and_then(|a| a.first())
            .and_then(|c| c.get("text"))
            .and_then(serde_json::Value::as_str)?;
        let (limit, resets) = super::accounts::claude_limit_notice(text)?;
        return Some(LimitStop {
            menu: false,
            limit: format!("{limit} limit"),
            resets: (!resets.is_empty()).then_some(resets),
        });
    }
    None
}

/// Sessions stopped at a limit whose terminal no pane shows, read from
/// their transcripts (`tail_of` gives a session's transcript tail). Each
/// stop is recorded in `memo.stopped` and reported once per reset.
pub fn unreachable(
    live: &[Live],
    panes: &[Pane],
    tail_of: &dyn Fn(&str) -> Option<String>,
    memo: &mut Memo,
) -> Vec<Done> {
    let mut out = Vec::new();
    for l in live {
        if panes.iter().any(|p| p.tty == l.tty) {
            continue;
        }
        let Some(st) = tail_of(&l.session_id).as_deref().and_then(transcript_stop) else {
            memo.reported.remove(&l.session_id);
            continue;
        };
        memo.stopped
            .insert(l.session_id.clone(), (st.clone(), "transcript".into()));
        let key = st.resets.clone().unwrap_or_default();
        if memo.reported.get(&l.session_id) == Some(&key) {
            continue;
        }
        memo.reported.insert(l.session_id.clone(), key);
        out.push(Done::Unreachable(l.session_id.clone(), st.limit));
    }
    out
}

/// The OTLP spans for a pass (design 31.7): a zero-length
/// `capacity.limit.stop` for each session acted on or reported, and a
/// `capacity.limit.resume` for each one that went on, each on the
/// session's own trace beside its `usage_limit.wait` span.
pub fn spans(
    machine: &str,
    now: i64,
    live: &[Live],
    memo: &Memo,
    done: &[Done],
) -> Vec<crate::otel::span::Span> {
    use crate::otel::span::{self as sp, Attrs, Kind, Span};
    const H: &str = "claude-code";
    let account = |sid: &str| {
        live.iter()
            .find(|l| l.session_id == sid)
            .map_or_default(|l| l.account.clone())
    };
    let at = sp::ns(now);
    let t = now.to_string();
    let mut out = Vec::new();
    let mut push = |sid: &str, name: &str, a: Attrs, error: bool| {
        out.push(Span {
            machine: machine.to_owned(),
            trace_id: sp::trace_id(H, sid),
            span_id: sp::span_id(&[H, sid, name, &t]),
            parent: Some(sp::session_span_id(H, sid)),
            name: name.to_owned(),
            kind: Kind::Internal,
            start_ns: at,
            end_ns: at,
            attrs: a,
            error,
        });
    };
    let mut stop = |sid: &str, action: &str, error: bool| {
        let mut a = Attrs::default();
        a.s("session.id", sid)
            .s("foremain.harness", H)
            .s("foremain.account", account(sid))
            .s("foremain.capacity.action", action);
        if let Some((st, source)) = memo.stopped.get(sid) {
            a.s("foremain.limit.name", st.limit.as_str())
                .s(
                    "foremain.limit.resets",
                    st.resets.clone().unwrap_or_default(),
                )
                .s("foremain.limit.source", source.as_str())
                .b("foremain.limit.menu", st.menu);
        }
        push(sid, "capacity.limit.stop", a, error);
    };
    let mut resumes = Vec::new();
    for d in done {
        match d {
            Done::Continued(s) => {
                stop(s, "continue", false);
                resumes.push((s.clone(), account(s), account(s), "continue"));
            }
            Done::Resumed {
                session_id,
                from,
                to,
            } => {
                stop(session_id, "resume", false);
                resumes.push((session_id.clone(), from.clone(), to.clone(), "resume"));
            }
            Done::Ask { waiting, .. } => waiting.iter().for_each(|s| stop(s, "ask", false)),
            Done::Waiting(s, _) => stop(s, "wait", false),
            Done::Failed(s, _) => stop(s, "failed", true),
            Done::Unreachable(s, _) => stop(s, "none", false),
        }
    }
    for (sid, from, to, action) in resumes {
        let mut a = Attrs::default();
        a.s("session.id", sid.as_str())
            .s("foremain.harness", H)
            .s("foremain.account.from", from)
            .s("foremain.account.to", to)
            .s("foremain.capacity.action", action);
        push(&sid, "capacity.limit.resume", a, false);
    }
    out
}

/// Send the pass's spans when an OTLP endpoint is set (26.3); a failure is
/// logged and changes nothing else.
fn send_spans(ctx: &super::ctx::Ctx, spans: &[crate::otel::span::Span]) {
    if spans.is_empty() {
        return;
    }
    let config_dir = ctx
        .env
        .get("XDG_CONFIG_HOME")
        .filter(|s| s.starts_with('/'))
        .map_or_else(|| ctx.home.join(".config"), std::path::PathBuf::from);
    let Some(base) = crate::otel::send::endpoint(
        |k| ctx.env.get(k).map(str::to_owned),
        Some(&config_dir.join("foremain")),
    ) else {
        return;
    };
    let party = foremain_bus::location::load_config(&foremain_bus::Env::from_process())
        .map_or_else(|_| String::new(), |c| c.party);
    let sender = crate::otel::send::Sender::new(&base, Duration::from_secs(10));
    if let Err(e) = sender.post(
        "/v1/traces",
        &crate::otel::span::encode_traces(spans, &party),
    ) {
        eprintln!("keeper: limit spans: {e}");
    }
}

/// tmux panes.
#[derive(Debug, Default)]
pub struct Tmux;

fn run(prog: &str, args: &[&str]) -> Option<String> {
    match foremain_git::run(prog, args, None, Duration::from_secs(10)) {
        foremain_git::Outcome::Success(o) => Some(o.stdout),
        _ => None,
    }
}

impl Panes for Tmux {
    fn list(&self) -> Vec<Pane> {
        run(
            "tmux",
            &["list-panes", "-a", "-F", "#{pane_id}\t#{pane_tty}"],
        )
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let (id, tty) = l.split_once('\t')?;
            Some(Pane {
                id: id.into(),
                tty: tty.into(),
            })
        })
        .collect()
    }
    fn text(&self, id: &str) -> String {
        run("tmux", &["capture-pane", "-p", "-t", id]).unwrap_or_default()
    }
    fn foreground(&self, id: &str) -> Option<String> {
        run(
            "tmux",
            &["display-message", "-p", "-t", id, "#{pane_current_command}"],
        )
        .map(|s| s.trim().to_owned())
    }
    fn send(&self, id: &str, key: &Key) -> Result<(), String> {
        let ok = match key {
            Key::Escape => run("tmux", &["send-keys", "-t", id, "Escape"]),
            Key::Enter => run("tmux", &["send-keys", "-t", id, "Enter"]),
            Key::Text(t) => run("tmux", &["send-keys", "-t", id, "-l", t]),
        };
        std::thread::sleep(Duration::from_millis(400));
        ok.map(|_| ())
            .ok_or_else(|| format!("tmux send-keys to {id} failed"))
    }
}

/// iTerm2 sessions (macOS).
#[derive(Debug, Default)]
pub struct Iterm;

fn osa(script: &str) -> Option<String> {
    run("osascript", &["-e", script])
}

fn by_id(id: &str, body: &str) -> String {
    format!(
        "tell application \"iTerm2\"\nrepeat with w in windows\nrepeat with t in tabs of w\nrepeat with s in sessions of t\nif (id of s) is {} then\n{body}\nend if\nend repeat\nend repeat\nend repeat\nend tell",
        super::terminal::osa_str(id)
    )
}

impl Panes for Iterm {
    fn list(&self) -> Vec<Pane> {
        osa("tell application \"iTerm2\"\nset out to \"\"\nrepeat with w in windows\nrepeat with t in tabs of w\nrepeat with s in sessions of t\nset out to out & (id of s) & (ASCII character 9) & (tty of s) & (ASCII character 10)\nend repeat\nend repeat\nend repeat\nreturn out\nend tell")
            .unwrap_or_default()
            .lines()
            .filter_map(|l| {
                let (id, tty) = l.split_once('\t')?;
                Some(Pane { id: id.into(), tty: tty.into() })
            })
            .collect()
    }
    fn text(&self, id: &str) -> String {
        osa(&by_id(id, "return contents of s")).unwrap_or_default()
    }
    fn foreground(&self, id: &str) -> Option<String> {
        let tty = self.list().into_iter().find(|p| p.id == id)?.tty;
        let ps = run(
            "ps",
            &["-t", tty.trim_start_matches("/dev/"), "-o", "stat=,comm="],
        )?;
        ps.lines()
            .find(|l| l.split_whitespace().next().is_some_and(|s| s.contains('+')))
            .and_then(|l| l.split_whitespace().nth(1))
            .map(|c| c.rsplit('/').next().unwrap_or(c).to_owned())
    }
    fn send(&self, id: &str, key: &Key) -> Result<(), String> {
        let body = match key {
            Key::Escape => "tell s to write text (ASCII character 27) newline NO".to_owned(),
            Key::Enter => "tell s to write text \"\"".to_owned(),
            Key::Text(t) => format!(
                "tell s to write text {} newline NO",
                super::terminal::osa_str(t)
            ),
        };
        let r = osa(&by_id(id, &body));
        std::thread::sleep(Duration::from_millis(400));
        r.map(|_| ())
            .ok_or_else(|| format!("iTerm2 write to {id} failed"))
    }
}

/// `capacity.policy` from the user config.
pub fn policy_words(c: &foremain_core::user_config::UserConfig) -> Vec<String> {
    c.section("capacity")
        .and_then(|c| c.get("policy"))
        .and_then(serde_norway::Value::as_sequence)
        .map_or_default(|s| {
            s.iter()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect()
        })
}

/// `capacity.sign_in` from the user config: `per-directory` or `shared`
/// (design 31.9); `None` when absent or anything else, and the keeper then
/// follows the operating system (shared on macOS).
pub fn sign_in_kind(c: &foremain_core::user_config::UserConfig) -> Option<SignIn> {
    match c
        .section("capacity")
        .and_then(|c| c.get("sign_in"))
        .and_then(serde_norway::Value::as_str)
    {
        Some("per-directory") => Some(SignIn::PerDirectory),
        Some("shared") => Some(SignIn::Shared),
        _ => None,
    }
}

/// This computer's sign-in kind: `capacity.sign_in`, else shared on macOS
/// and per directory elsewhere.
fn sign_in_here(ctx: &super::ctx::Ctx) -> SignIn {
    let os = if cfg!(target_os = "macos") {
        SignIn::Shared
    } else {
        SignIn::PerDirectory
    };
    sign_in_kind(&crate::user_config::load(ctx.env.vars()).or_default()).unwrap_or(os)
}

/// One keeper pass on this computer: read the accounts and every live
/// Claude Code session's pane, recover what is stopped, raise the sign-in
/// ask, post a bus line per thing done. Returns the lines.
pub fn recover_once(ctx: &super::ctx::Ctx, words: &[String]) -> Result<Vec<String>, String> {
    let cache = super::accounts::refresh(ctx, false)?;
    let live: Vec<Live> = super::collect::claude_live(ctx)
        .into_values()
        .filter_map(|e| {
            let pid = e.pid?;
            // A session with no terminal stays: no pane matches it, and its
            // transcript says whether it is stopped (`unreachable`).
            let tty = run("ps", &["-o", "tty=", "-p", &pid.to_string()])
                .map(|t| t.trim().to_owned())
                .filter(|t| !t.is_empty() && t != "??")
                .map_or_default(|t| format!("/dev/{t}"));
            Some(Live {
                session_id: e.session_id.clone(),
                tty,
                account: e.account.clone().unwrap_or_else(|| "default".into()),
                busy: e.status.as_deref() == Some("busy"),
            })
        })
        .collect();
    let rooms = rooms(&cache, &live);
    let memo_path = ctx.keeper_dir().join("limits.json");
    let mut memo: Memo = std::fs::read(&memo_path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let o = Opts {
        sign_in: sign_in_here(ctx),
        policy: Policy::default(),
        balance: words.iter().any(|w| w == "balance-accounts"),
        now: ctx.now,
        settle: Duration::from_secs(20),
    };
    let (mut done, panes) = if cfg!(target_os = "macos") {
        (pass(&Iterm, &live, &rooms, &mut memo, &o), Iterm.list())
    } else {
        (pass(&Tmux, &live, &rooms, &mut memo, &o), Tmux.list())
    };
    // Sessions no pane shows: their transcripts (31.2, transcript fallback).
    let transcripts = super::collect::claude_transcripts(ctx);
    let tail_of = |sid: &str| {
        transcripts
            .get(sid)
            .and_then(|p| super::collect::read_tail(p, 64 * 1024))
            .map(|(t, _)| t)
    };
    done.extend(unreachable(&live, &panes, &tail_of, &mut memo));
    send_spans(ctx, &spans(&ctx.machine, ctx.now, &live, &memo, &done));
    std::fs::create_dir_all(ctx.keeper_dir()).map_err(|e| e.to_string())?;
    std::fs::write(
        &memo_path,
        serde_json::to_vec(&memo).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    let mut lines = Vec::new();
    for d in &done {
        if let Done::Ask { from, waiting } = d {
            let r = foremain_core::ask::Raise {
                harness: "claude-code".into(),
                session_id: waiting.first().cloned().unwrap_or_default(),
                session: "limit recovery".into(),
                machine: ctx.machine.clone(),
                repo: None,
                title: format!(
                    "Account {from} is full on {}: sign in to another account (/login)",
                    ctx.machine
                ),
                why: format!(
                    "{} session(s) wait at the limit. Once the signed-in account has room, the keeper closes each limit menu and sends continue. It never chooses usage credits.",
                    waiting.len()
                ),
                options: vec!["signed in".into(), "wait for the reset".into()],
                if_silent: "the sessions wait for the reset".into(),
                attribution: foremain_core::team::Attribution::default(),
                route: "self".into(),
            };
            if let Err(e) = super::asks::raise(&ctx.asks(), &r, ctx.now * 1000) {
                eprintln!("keeper: limit recovery ask: {e}");
            }
        }
        lines.push(line(&ctx.machine, d));
    }
    if let Some(bus) = ctx.config.bus.as_deref()
        && !lines.is_empty()
        && let Ok(opened) = foremain_bus::ops::open(&ctx.env, &ctx.home, Some(bus))
    {
        for l in &lines {
            let o = foremain_bus::ops::PostOpts {
                level: "warn".into(),
                topic: "capacity".into(),
                msg: l.clone(),
                force: true,
                ..Default::default()
            };
            if let Err(e) = foremain_bus::ops::post(&opened.bus, &opened.identity, &o) {
                eprintln!("keeper: bus: {e}");
            }
        }
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// A pane at Claude Code's limit menu, as on 4 Dec 2026.
    const MENU: &str = "⏺ Running the postgres audit on the primary.\n\n  ⎿  Waiting…\n\n You've hit your weekly limit · resets Dec 8 at 7am (Europe/Berlin)\n\n What do you want to do?\n\n ❯ 1. Stop and wait for limit to reset\n   2. Wait until Dec 8\n   3. Switch to usage credits\n\n Enter to confirm · Esc to cancel · /usage-credits to learn more\n";

    struct Fake {
        panes: Vec<(String, String, RefCell<String>, RefCell<String>)>,
        sent: RefCell<Vec<(String, Key)>>,
    }

    impl Fake {
        fn new(p: &[(&str, &str, &str)]) -> Self {
            Self {
                panes: p
                    .iter()
                    .map(|(id, tty, text)| {
                        (
                            (*id).into(),
                            (*tty).into(),
                            RefCell::new((*text).into()),
                            RefCell::new("claude".into()),
                        )
                    })
                    .collect(),
                sent: RefCell::new(vec![]),
            }
        }
    }

    impl Panes for Fake {
        fn list(&self) -> Vec<Pane> {
            self.panes
                .iter()
                .map(|(id, tty, _, _)| Pane {
                    id: id.clone(),
                    tty: tty.clone(),
                })
                .collect()
        }
        fn text(&self, id: &str) -> String {
            self.panes
                .iter()
                .find(|p| p.0 == id)
                .map_or_default(|p| p.2.borrow().clone())
        }
        fn foreground(&self, id: &str) -> Option<String> {
            self.panes
                .iter()
                .find(|p| p.0 == id)
                .map(|p| p.3.borrow().clone())
        }
        fn send(&self, id: &str, key: &Key) -> Result<(), String> {
            if *key == Key::Text("/exit".into())
                && let Some(p) = self.panes.iter().find(|p| p.0 == id)
            {
                *p.3.borrow_mut() = "bash".into();
            }
            self.sent.borrow_mut().push((id.into(), key.clone()));
            Ok(())
        }
    }

    fn live(sid: &str, tty: &str, acct: &str) -> Live {
        Live {
            session_id: sid.into(),
            tty: tty.into(),
            account: acct.into(),
            busy: false,
        }
    }

    fn room(name: &str, used: f64, n: usize) -> Room {
        Room {
            name: name.into(),
            dir: format!("/h/.claude-acct-{name}"),
            used_percent: Some(used),
            maxed: used >= 100.0,
            sessions: n,
        }
    }

    fn opts(sign_in: SignIn) -> Opts {
        Opts {
            sign_in,
            policy: Policy::default(),
            balance: false,
            now: 1000,
            settle: Duration::ZERO,
        }
    }

    fn texts(f: &Fake) -> Vec<String> {
        f.sent
            .borrow()
            .iter()
            .map(|(_, k)| match k {
                Key::Escape => "<esc>".to_owned(),
                Key::Enter => "<enter>".to_owned(),
                Key::Text(t) => t.chars().take(40).collect(),
            })
            .collect()
    }

    #[test]
    fn per_directory_resumes_the_same_session_on_an_account_with_room() {
        let f = Fake::new(&[("%1", "/dev/pts/1", MENU), ("%2", "/dev/pts/2", "❯ \n")]);
        let l = [
            live("s1", "/dev/pts/1", "default"),
            live("s2", "/dev/pts/2", "default"),
        ];
        let rooms = [room("default", 100.0, 2), room("army", 6.0, 1)];
        let mut memo = Memo::default();
        let done = pass(&f, &l, &rooms, &mut memo, &opts(SignIn::PerDirectory));
        assert_eq!(
            done,
            vec![Done::Resumed {
                session_id: "s1".into(),
                from: "default".into(),
                to: "army".into()
            }]
        );
        let t = texts(&f);
        assert_eq!(t[0], "<esc>");
        assert_eq!(t[1], "/exit");
        assert!(
            t[3].starts_with("export CLAUDE_CONFIG_DIR='/h/.claude-acc"),
            "{t:?}"
        );
        assert!(
            t.iter()
                .any(|x| x.starts_with("You stopped at a usage limit"))
        );
        // The idle session was not touched, and s1 is not acted on twice.
        assert!(f.sent.borrow().iter().all(|(id, _)| id == "%1"));
        assert_eq!(
            pass(&f, &l, &rooms, &mut memo, &opts(SignIn::PerDirectory)),
            vec![]
        );
    }

    #[test]
    fn a_shared_sign_in_asks_once_then_continues_after_the_login() {
        let f = Fake::new(&[("w1", "/dev/ttys005", MENU), ("w2", "/dev/ttys021", MENU)]);
        let l = [
            live("a", "/dev/ttys005", "default"),
            live("b", "/dev/ttys021", "default"),
        ];
        let mut memo = Memo::default();
        let full = [room("default", 100.0, 2)];
        let done = pass(&f, &l, &full, &mut memo, &opts(SignIn::Shared));
        assert_eq!(
            done,
            vec![Done::Ask {
                from: "default".into(),
                waiting: vec!["a".into(), "b".into()]
            }]
        );
        assert!(f.sent.borrow().is_empty());
        assert_eq!(
            pass(&f, &l, &full, &mut memo, &opts(SignIn::Shared)),
            vec![]
        );
        // The person signs in to an account with room.
        let fresh = [room("default", 13.0, 2)];
        let done = pass(&f, &l, &fresh, &mut memo, &opts(SignIn::Shared));
        assert_eq!(
            done,
            vec![Done::Continued("a".into()), Done::Continued("b".into())]
        );
        assert_eq!(texts(&f).iter().filter(|t| *t == "<esc>").count(), 2);
    }

    #[test]
    fn nothing_paid_is_ever_sent() {
        struct Spy(RefCell<Vec<Key>>);
        impl Panes for Spy {
            fn list(&self) -> Vec<Pane> {
                vec![]
            }
            fn text(&self, _: &str) -> String {
                String::new()
            }
            fn foreground(&self, _: &str) -> Option<String> {
                None
            }
            fn send(&self, _: &str, k: &Key) -> Result<(), String> {
                self.0.borrow_mut().push(k.clone());
                Ok(())
            }
        }
        let s = Spy(RefCell::new(vec![]));
        for bad in ["3", "/usage-credits", "Switch to usage credits"] {
            assert!(
                send_checked(&s, "x", &[Key::Escape, Key::Text(bad.into()), Key::Enter]).is_err()
            );
        }
        assert!(s.0.borrow().is_empty());
        assert!(MENU.contains("Switch to usage credits"));
    }

    #[test]
    fn rooms_take_the_fullest_window_and_count_live_sessions() {
        let c: Cache = serde_json::from_str(r#"{"schema":"accounts.v1","machine":"h","collected_at":1,"accounts":[
            {"harness":"claude-code","account":"a@example.com","home":"/h/.claude","sessions":[],"name":"default","usage_at":1,
             "limits":[{"name":"5h","used_percent":21.0,"maxed":false,"resets":"","seen_at":1},{"name":"week","used_percent":92.0,"maxed":false,"resets":"","seen_at":1}]}]}"#).unwrap();
        let r = rooms(&c, &[live("s", "t", "default")]);
        assert_eq!(r[0].used_percent, Some(92.0));
        assert_eq!(r[0].sessions, 1);
        assert!(!signed_in_has_room(&r, &Policy::default()));
    }

    const STOPPED: &str = concat!(
        r#"{"type":"user","message":{"role":"user","content":"go on"}}"#,
        "\n",
        r#"{"type":"assistant","message":{"model":"<synthetic>","content":[{"type":"text","text":"You've hit your weekly limit · resets Dec 8 at 7am (Europe/Berlin)"}]}}"#,
        "\n",
        r#"{"type":"system","subtype":"turn_duration"}"#,
        "\n"
    );

    #[test]
    fn a_transcript_ending_in_the_limit_notice_is_a_stop() {
        let st = transcript_stop(STOPPED).unwrap();
        assert_eq!(st.limit, "weekly limit");
        assert_eq!(st.resets.as_deref(), Some("Dec 8 at 7am (Europe/Berlin)"));
        assert!(!st.menu);
        // A real model call after the notice: it went on.
        let went_on = format!(
            "{STOPPED}{}\n",
            r#"{"type":"assistant","message":{"model":"claude-x","content":[{"type":"text","text":"Continuing."}]}}"#
        );
        assert_eq!(transcript_stop(&went_on), None);
        assert_eq!(transcript_stop(""), None);
    }

    #[test]
    fn a_stopped_session_no_pane_shows_is_reported_once_per_reset() {
        let panes = vec![Pane {
            id: "%1".into(),
            tty: "/dev/pts/1".into(),
        }];
        let live = vec![
            live("seen", "/dev/pts/1", "a"),
            live("hidden", "", "a"),
            live("fine", "/dev/pts/9", "a"),
        ];
        let tails = RefCell::new(STOPPED.to_owned());
        let tail_of = |sid: &str| (sid != "fine").then(|| tails.borrow().clone());
        let mut memo = Memo::default();
        let d = unreachable(&live, &panes, &tail_of, &mut memo);
        assert_eq!(
            d,
            [Done::Unreachable("hidden".into(), "weekly limit".into())]
        );
        assert_eq!(memo.stopped["hidden"].1, "transcript");
        assert_eq!(
            unreachable(&live, &panes, &tail_of, &mut memo),
            Vec::<Done>::new()
        );
        *tails.borrow_mut() = STOPPED.replace("Dec 8", "Dec 15");
        assert_eq!(unreachable(&live, &panes, &tail_of, &mut memo).len(), 1);
        assert!(line("m", &d[0]).contains("cannot type into"));
    }

    #[test]
    fn each_stop_and_resume_is_a_zero_length_span_on_the_sessions_trace() {
        use crate::otel::span::{self as sp, Attr};
        let live = vec![live("s1", "/dev/pts/1", "a"), live("s2", "", "a")];
        let mut memo = Memo::default();
        memo.stopped.insert(
            "s1".into(),
            (
                LimitStop {
                    menu: true,
                    limit: "weekly limit".into(),
                    resets: Some("Dec 8".into()),
                },
                "pane".into(),
            ),
        );
        let done = vec![
            Done::Resumed {
                session_id: "s1".into(),
                from: "a".into(),
                to: "b".into(),
            },
            Done::Unreachable("s2".into(), "weekly limit".into()),
        ];
        let s = spans("m", 1000, &live, &memo, &done);
        let names: Vec<&str> = s.iter().map(|x| x.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "capacity.limit.stop",
                "capacity.limit.stop",
                "capacity.limit.resume"
            ]
        );
        assert!(s.iter().all(|x| x.start_ns == x.end_ns));
        assert_eq!(s[0].trace_id, sp::trace_id("claude-code", "s1"));
        assert_eq!(s[0].parent, Some(sp::session_span_id("claude-code", "s1")));
        assert_eq!(
            s[0].attrs.get("foremain.limit.source"),
            Some(&Attr::Str("pane".into()))
        );
        assert_eq!(
            s[1].attrs.get("foremain.capacity.action"),
            Some(&Attr::Str("none".into()))
        );
        assert_eq!(
            s[2].attrs.get("foremain.account.to"),
            Some(&Attr::Str("b".into()))
        );
        assert_eq!(spans("m", 1000, &live, &memo, &[]).len(), 0);
    }
}
