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

use foremain_core::capacity::{self, Action, Dialog, Key, Lane, LimitStop, Policy, Room, SignIn};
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
    /// Its visible text with styles as escape sequences, where the terminal
    /// gives them; `None` elsewhere.
    fn styled(&self, _id: &str) -> Option<String> {
        None
    }
    /// The command in its foreground (`claude`, `bash`), where known.
    fn foreground(&self, id: &str) -> Option<String>;
    /// Send one key.
    fn send(&self, id: &str, key: &Key) -> Result<(), String>;
}

/// The terminals whose panes the keeper can read and type into here.
pub fn terminals() -> Vec<Box<dyn Panes>> {
    if cfg!(target_os = "macos") {
        vec![Box::new(Iterm), Box::new(Tmux)]
    } else {
        vec![Box::new(Tmux)]
    }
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
    /// Its working directory, the only folder a move trusts for it.
    pub cwd: String,
    /// Its command line, whose flags its resume carries.
    pub argv: Vec<String>,
    /// `argv` is the exact command line (`/proc`), not `ps` output split
    /// at spaces.
    pub argv_exact: bool,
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

/// An account with live sessions at this percent of a window, and no other
/// account they could move to, is asked about once, before its limit
/// (design 31.9).
pub const EARLY_ASK_PCT: f64 = 80.0;

/// One thing a pass did, for the bus and the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Done {
    /// A session continued on the signed-in account.
    Continued(String),
    /// An account is nearly full and its sessions have nowhere to move: a
    /// person is asked to sign in to another account before the limit.
    EarlyAsk {
        /// The account.
        account: String,
        /// Its fullest window's used percent.
        used: u32,
        /// Live sessions on it.
        sessions: usize,
        /// The machine's sign-in is shared: the remedy is `/login`, not
        /// another account directory.
        shared: bool,
    },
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
    /// Something failed. The flag: a person is asked (at most once per
    /// [`ASK_AGAIN_SECS`] for the same session).
    Failed(String, String, bool),
    /// A move did not reach a prompt on the new account; the session was
    /// put back on its old account, and a person is asked (at most once per
    /// [`ASK_AGAIN_SECS`] for the same session).
    MovedBack {
        /// Session id.
        session_id: String,
        /// The account it is back on.
        from: String,
        /// The account it did not reach.
        to: String,
        /// Why.
        why: String,
        /// Whether a person is asked.
        ask: bool,
    },
    /// Not moved because its background work is running; it stays at its
    /// prompt on this account and a later pass tries again. The flag: it is
    /// stopped at a limit and a person is asked (at most once per
    /// [`ASK_AGAIN_SECS`]).
    Deferred(String, String, bool),
    /// Stopped at a limit (read from its transcript) in a terminal the
    /// keeper cannot read or type into.
    Unreachable(String, String),
}

/// The account rooms from an accounts cache and the live sessions.
pub fn rooms(cache: &Cache, live: &[Live]) -> Vec<Room> {
    rooms_counted(cache, |name| {
        live.iter().filter(|l| l.account == name).count()
    })
}

/// [`rooms`] with the live sessions on each account counted by `count`
/// (its name in, its session count out): `top` counts its rows.
pub fn rooms_counted(cache: &Cache, count: impl Fn(&str) -> usize) -> Vec<Room> {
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
            sessions: count(&a.name),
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

/// Answer the dialogs a pane shows until it shows none (design 31.3):
/// each is answered by its own safe option; the folder-trust check only
/// for the session's own folder, never the home folder.
fn answer_dialogs(p: &dyn Panes, id: &str, cwd: &str, o: &Opts) -> Result<(), String> {
    let same = |a: &str, b: &str| {
        !a.is_empty() && !b.is_empty() && a.trim_end_matches('/') == b.trim_end_matches('/')
    };
    for _ in 0..8 {
        let text = p.text(id);
        let Some(d) = capacity::detect_dialog(&text) else {
            return Ok(());
        };
        if let Dialog::FolderTrust { path, home } = &d
            && (*home || !same(path, cwd))
        {
            return Err(format!(
                "the folder-trust check names {path}, not the session's own folder {cwd}; not answered"
            ));
        }
        let keys = capacity::answer(&d, &text)
            .ok_or_else(|| format!("{d:?} has no safe answer on screen"))?;
        for k in &keys {
            p.send(id, k)?;
        }
        std::thread::sleep(o.settle / 4);
    }
    Err("dialogs kept appearing".into())
}

fn is_client(c: &str) -> bool {
    c == "claude" || c == "node"
}

/// Why a client did not exit.
enum NoExit {
    /// It has background work running: answered "Stay", so it is still at
    /// its prompt and the move waits for a later pass.
    Busy,
    /// Anything else.
    Failed(String),
}

/// End the client: out of the menu and `/exit`; once the pane is at its
/// shell, `Ok`. When "Background work is running" asks, it answers "Stay"
/// and returns [`NoExit::Busy`]: moving that work to the background keeps
/// the session running detached, and a resume elsewhere is then refused.
fn exit_to_shell(p: &dyn Panes, id: &str, at_menu: bool, o: &Opts) -> Result<(), NoExit> {
    let failed = |e: String| NoExit::Failed(e);
    send_checked(p, id, &capacity::exit_keys(at_menu)).map_err(failed)?;
    let step = Duration::from_millis(500);
    let mut waited = Duration::ZERO;
    loop {
        if p.foreground(id).is_some_and(|c| !is_client(&c)) {
            return Ok(());
        }
        let text = p.text(id);
        if let Some(d @ Dialog::BackgroundWork) = capacity::detect_dialog(&text) {
            let keys = capacity::answer(&d, &text).ok_or_else(|| {
                failed("the background-work dialog has no Stay option on screen".into())
            })?;
            for k in &keys {
                p.send(id, k).map_err(failed)?;
            }
            return Err(NoExit::Busy);
        }
        if waited >= o.settle {
            return Err(failed("the client did not exit".into()));
        }
        std::thread::sleep(step);
        waited += step;
    }
}

/// Resume the session under `dir` from the shell, answer its dialogs and
/// check it reached a prompt there: the client in the foreground showing
/// its input prompt ([`capacity::at_prompt`]) with no dialog and no limit
/// menu. Nothing is typed unless the pane is at its shell.
fn start_on(
    p: &dyn Panes,
    id: &str,
    (dir, default_dir): (&str, bool),
    flags: &[String],
    l: &Live,
    o: &Opts,
) -> Result<(), String> {
    if p.foreground(id).is_none_or(|c| is_client(&c)) {
        return Err("the pane is not at its shell; no resume typed".into());
    }
    let line = capacity::resume_line_with(dir, &l.session_id, default_dir, flags);
    send_checked(p, id, &[Key::Text(line), Key::Enter])?;
    std::thread::sleep(o.settle);
    answer_dialogs(p, id, &l.cwd, o)?;
    std::thread::sleep(o.settle / 4);
    let text = p.text(id);
    if !p.foreground(id).is_some_and(|c| is_client(&c)) {
        return Err("the client is not running after the resume".into());
    }
    if let Some(d) = capacity::detect_dialog(&text) {
        return Err(format!("still at {d:?} after the resume"));
    }
    if capacity::detect(&text).is_some() {
        return Err("at a limit menu after the resume".into());
    }
    if !capacity::at_prompt(&text) {
        return Err("no input prompt on screen after the resume".into());
    }
    Ok(())
}

/// How one move ended.
enum Moved {
    /// At a prompt on the new account.
    There,
    /// Back at a prompt on the old account, with why.
    Back(String),
    /// Not moved: its background work is running; still at its prompt.
    Deferred,
}

/// What a move's result reports.
fn moved_done(r: Result<Moved, String>, session_id: String, from: String, to: String) -> Done {
    match r {
        Ok(Moved::There) => Done::Resumed {
            session_id,
            from,
            to,
        },
        Ok(Moved::Back(why)) => Done::MovedBack {
            session_id,
            from,
            to,
            why,
            ask: false,
        },
        Ok(Moved::Deferred) => Done::Deferred(session_id, from, false),
        Err(e) => Done::Failed(session_id, e, false),
    }
}

/// Move a session to `to_dir` (design 31.3): exit, resume there with its
/// own flags, answer the dialogs, check the prompt; when that fails, put
/// it back on `from_dir` the same way. A lane is never left at a shell
/// while either account can take it.
fn move_session(
    p: &dyn Panes,
    id: &str,
    at_menu: bool,
    to: (&str, bool),
    from: (&str, bool),
    l: &Live,
    o: &Opts,
) -> Result<Moved, String> {
    // An unknown flag stops the move before anything is typed.
    let flags = if l.argv_exact {
        capacity::resume_flags(&l.argv)
    } else {
        capacity::resume_flags_from_ps(&l.argv)
    }
    .map_err(|e| format!("{e}; left as it is"))?;
    match exit_to_shell(p, id, at_menu, o) {
        Ok(()) => {}
        Err(NoExit::Busy) => return Ok(Moved::Deferred),
        Err(NoExit::Failed(e)) => return Err(format!("{e}; left as it is")),
    }
    match start_on(p, id, to, &flags, l, o) {
        Ok(()) => {
            send_checked(p, id, &capacity::continue_keys(false))?;
            Ok(Moved::There)
        }
        Err(why) => {
            // Put it back only from the shell: a client the failed move
            // started must exit first, or the resume line would be typed
            // into it.
            if p.foreground(id).is_some_and(|c| is_client(&c)) {
                // Escape first: it closes a dialog or menu the client may
                // still show, and does nothing at a prompt.
                if let Err(e) = exit_to_shell(p, id, true, o) {
                    let e = match e {
                        NoExit::Busy => "it has background work running".to_owned(),
                        NoExit::Failed(e) => e,
                    };
                    return Err(format!(
                        "{why}; the client on the new account did not exit ({e}), so it was not put back"
                    ));
                }
            }
            match start_on(p, id, from, &flags, l, o) {
                Ok(()) => Ok(Moved::Back(why)),
                Err(back) => Err(format!(
                    "{why}; putting it back on its old account failed too: {back}"
                )),
            }
        }
    }
}

/// Where an account directory keeps its transcripts: `projects/` with
/// links resolved; `None` when it has none yet.
fn projects_of(dir: &str) -> Option<std::path::PathBuf> {
    std::fs::canonicalize(std::path::Path::new(dir).join("projects")).ok()
}

/// The rooms a session on `account` can move to: `claude --resume` finds a
/// session only in the `projects/` it was written to, so a room keeping its
/// own `projects/` is left out ("No conversation found" there). Rooms whose
/// `projects/` is not known, and every room when the session's own is not
/// known, stay in.
pub fn rooms_sharing(
    rooms: &[Room],
    account: &str,
    projects: impl Fn(&str) -> Option<std::path::PathBuf>,
) -> Vec<Room> {
    let own = rooms
        .iter()
        .find(|r| r.name == account)
        .and_then(|r| projects(&r.dir));
    rooms
        .iter()
        .filter(|r| match (&own, projects(&r.dir)) {
            (Some(a), Some(b)) => *a == b,
            _ => true,
        })
        .cloned()
        .collect()
}

/// Accounts at [`EARLY_ASK_PCT`] or more, not yet full, with live
/// sessions and no other account they could move to: none below the
/// ceiling and the lane cap among the accounts sharing their `projects/`
/// ([`rooms_sharing`]); with a shared sign-in there is never one.
pub fn early_asks(
    rooms: &[Room],
    sign_in: SignIn,
    policy: &Policy,
    projects: impl Fn(&str) -> Option<std::path::PathBuf> + Copy,
) -> Vec<(String, f64, usize)> {
    rooms
        .iter()
        .filter(|r| r.sessions > 0 && !r.maxed)
        .filter_map(|r| {
            r.used_percent
                .filter(|u| *u >= EARLY_ASK_PCT)
                .map(|u| (r, u))
        })
        .filter(|(r, _)| {
            sign_in == SignIn::Shared
                || !rooms_sharing(rooms, &r.name, projects).iter().any(|o| {
                    o.name != r.name
                        && !o.maxed
                        && o.sessions < policy.lane_cap
                        && o.used_percent.is_some_and(|u| u < policy.ceiling)
                })
        })
        .map(|(r, u)| (r.name.clone(), u, r.sessions))
        .collect()
}

/// Plan each group of sessions whose accounts share one `projects/` with
/// only the rooms of that group ([`rooms_sharing`]).
fn plan_by_projects(lanes: Vec<Lane>, rooms: &[Room], o: &Opts, has_room: bool) -> Vec<Action> {
    let mut groups: Vec<(Vec<Room>, Vec<Lane>)> = Vec::new();
    for lane in lanes {
        let mine = rooms_sharing(rooms, &lane.account, projects_of);
        match groups.iter_mut().find(|(r, _)| *r == mine) {
            Some((_, ls)) => ls.push(lane),
            None => groups.push((mine, vec![lane])),
        }
    }
    groups
        .iter()
        .flat_map(|(r, ls)| capacity::plan(ls, r, o.sign_in, has_room, &o.policy))
        .collect()
}

/// Whether a session's move result asks a person, at most once per
/// [`ASK_AGAIN_SECS`] for the same session and kind (design 31.3.1): a
/// failure or a move put back always, a deferral for background work only when the session is
/// stopped at a limit.
fn mark_ask(done: &mut Done, memo: &mut Memo, o: &Opts) {
    let (key, ask) = match done {
        Done::Failed(sid, _, ask) => (format!("failed:{sid}"), ask),
        Done::MovedBack {
            session_id, ask, ..
        } => (format!("moved-back:{session_id}"), ask),
        Done::Deferred(sid, _, ask) if memo.stopped.contains_key(sid.as_str()) => {
            (format!("deferred:{sid}"), ask)
        }
        _ => return,
    };
    *ask = memo
        .asked
        .get(&key)
        .is_none_or(|t| o.now - t >= ASK_AGAIN_SECS);
    if *ask {
        memo.asked.insert(key, o.now);
    }
}

/// The early asks a pass raises: [`early_asks`], each account at most
/// once per [`ASK_AGAIN_SECS`].
fn early_done(rooms: &[Room], memo: &mut Memo, o: &Opts) -> Vec<Done> {
    let mut out = Vec::new();
    for (account, used, sessions) in early_asks(rooms, o.sign_in, &o.policy, projects_of) {
        let key = format!("early:{account}");
        if memo
            .asked
            .get(&key)
            .is_some_and(|t| o.now - t < ASK_AGAIN_SECS)
        {
            continue;
        }
        memo.asked.insert(key, o.now);
        out.push(Done::EarlyAsk {
            account,
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            used: used.round() as u32,
            sessions,
            shared: o.sign_in == SignIn::Shared,
        });
    }
    out
}

/// Each session's pane id and whether a limit menu is open in it.
type PaneIds = BTreeMap<String, (String, bool)>;

/// The sessions a pass acts on, read from their panes: those stopped at a
/// limit, and with `balance-accounts` the idle ones. Records every stop in
/// `memo`.
fn read_lanes(p: &dyn Panes, live: &[Live], memo: &mut Memo, o: &Opts) -> (Vec<Lane>, PaneIds) {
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
    (lanes, ids)
}

/// One pass: read panes, plan, act. Returns what was done; `memo` keeps a
/// session from being acted on twice within [`ACT_AGAIN_SECS`].
pub fn pass(p: &dyn Panes, live: &[Live], rooms: &[Room], memo: &mut Memo, o: &Opts) -> Vec<Done> {
    let (lanes, ids) = read_lanes(p, live, memo, o);
    let has_room = signed_in_has_room(rooms, &o.policy);
    let mut out = Vec::new();
    for a in plan_by_projects(lanes, rooms, o, has_room) {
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
                    Err(e) => {
                        let mut done = Done::Failed(session_id, e, false);
                        mark_ask(&mut done, memo, o);
                        out.push(done);
                    }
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
                let from_dir = rooms
                    .iter()
                    .find(|r| r.name == from)
                    .map_or_else(String::new, |r| r.dir.clone());
                let Some(l) = live.iter().find(|l| l.session_id == session_id) else {
                    continue;
                };
                let r = move_session(
                    p,
                    &id,
                    menu,
                    (&to_dir, to == "default"),
                    (&from_dir, from == "default"),
                    l,
                    o,
                );
                let mut done = moved_done(r, session_id, from, to);
                mark_ask(&mut done, memo, o);
                out.push(done);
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
    out.extend(early_done(rooms, memo, o));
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
        Done::EarlyAsk {
            account,
            used,
            sessions,
            shared: false,
        } => format!(
            "limit recovery on {machine}: account {account} is at {used}% with {sessions} session(s) and no other account has room; add one (foremain sessions accounts add <name>) before it fills and the keeper moves sessions there"
        ),
        Done::EarlyAsk {
            account,
            used,
            sessions,
            shared: true,
        } => format!(
            "limit recovery on {machine}: account {account} is at {used}% with {sessions} session(s); sign in to another account (/login) before it fills and the keeper continues the sessions there"
        ),
        Done::Ask { from, waiting } => format!(
            "limit recovery on {machine}: account {from} is full and {} session(s) wait; sign in to another account (/login) and the keeper continues them",
            waiting.len()
        ),
        Done::Waiting(s, why) => format!(
            "limit recovery on {machine}: session {} waits for its reset: {why}",
            short(s)
        ),
        Done::Failed(s, e, _) => format!(
            "limit recovery on {machine}: session {} not recovered: {e}",
            short(s)
        ),
        Done::MovedBack {
            session_id,
            from,
            to,
            why,
            ..
        } => format!(
            "limit recovery on {machine}: session {} did not reach a prompt on account {to} ({why}); it is back on {from}",
            short(session_id)
        ),
        Done::Deferred(s, from, _) => format!(
            "limit recovery on {machine}: session {} has background work running; it stays at its prompt on account {from} and the move is tried again later",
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
            Done::EarlyAsk { .. } => {}
            Done::Waiting(s, _) => stop(s, "wait", false),
            Done::Failed(s, _, _) => stop(s, "failed", true),
            Done::MovedBack { session_id, .. } => stop(session_id, "moved-back", true),
            Done::Deferred(s, _, _) => stop(s, "deferred", false),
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
    let config_dir = ctx.env.paths().config().ok();
    let Some(base) =
        crate::otel::send::endpoint(|k| ctx.env.get(k).map(str::to_owned), config_dir.as_deref())
    else {
        return;
    };
    let party =
        foremain_bus::location::load_config(&ctx.env).map_or_else(|_| String::new(), |c| c.party);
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
    fn styled(&self, id: &str) -> Option<String> {
        run("tmux", &["capture-pane", "-p", "-e", "-t", id])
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
            Key::Up => run("tmux", &["send-keys", "-t", id, "Up"]),
            Key::Down => run("tmux", &["send-keys", "-t", id, "Down"]),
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
            Key::Up => "tell s to write text ((ASCII character 27) & \"[A\") newline NO".to_owned(),
            Key::Down => {
                "tell s to write text ((ASCII character 27) & \"[B\") newline NO".to_owned()
            }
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

/// A process's command line and whether it is exact: `/proc/<pid>/cmdline`
/// where there is one, else `ps -o args=` split at spaces (not exact: a
/// value holding a space is cut there).
fn argv_of(pid: i64) -> (Vec<String>, bool) {
    if let Ok(b) = std::fs::read(format!("/proc/{pid}/cmdline")) {
        let argv = b
            .split(|c| *c == 0)
            .filter(|a| !a.is_empty())
            .map(|a| String::from_utf8_lossy(a).into_owned())
            .collect();
        return (argv, true);
    }
    let argv = run("ps", &["-o", "args=", "-p", &pid.to_string()])
        .unwrap_or_default()
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    (argv, false)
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

/// The early ask's title ending, what to do, and the option that says it
/// was done. With a shared sign-in the keeper never moves a session, so the
/// remedy is `/login`; otherwise another account directory.
pub fn early_ask_text(shared: bool) -> (&'static str, &'static str, &'static str) {
    if shared {
        (
            "sign in to another account before the limit",
            "Sign in to another account (/login) before the limit, and the keeper continues the sessions there.",
            "signed in",
        )
    } else {
        (
            "its sessions have nowhere to move",
            "No other signed-in account has room. Add one (foremain sessions accounts add <name>) before the limit, and the keeper moves sessions there.",
            "added an account",
        )
    }
}

/// The text of the ask one result raises.
#[derive(Debug, PartialEq, Eq)]
pub struct AskText {
    /// The session it is about; empty for an account.
    pub session_id: String,
    /// One line.
    pub title: String,
    /// What happened and what to do.
    pub why: String,
    /// The answers offered.
    pub options: Vec<String>,
    /// What happens when nobody answers.
    pub if_silent: String,
}

/// The ask a pass's result raises on `machine`, if any.
pub fn ask_text(machine: &str, d: &Done) -> Option<AskText> {
    let short = |s: &str| s.chars().take(8).collect::<String>();
    let ask =
        |session_id: &str, title: String, why: String, options: [&str; 2], if_silent: String| {
            Some(AskText {
                session_id: session_id.to_owned(),
                title,
                why,
                options: options.map(str::to_owned).to_vec(),
                if_silent,
            })
        };
    match d {
        Done::Ask { from, waiting } => ask(
            waiting.first().map_or("", String::as_str),
            format!("Account {from} is full on {machine}: sign in to another account (/login)"),
            format!(
                "{} session(s) wait at the limit. Once the signed-in account has room, the keeper closes each limit menu and sends continue. It never chooses usage credits.",
                waiting.len()
            ),
            ["signed in", "wait for the reset"],
            "the sessions wait for the reset".into(),
        ),
        Done::MovedBack {
            session_id,
            from,
            to,
            why,
            ask: true,
        } => ask(
            session_id,
            format!("A session on {machine} could not move from account {from} to {to}"),
            format!(
                "It is back on {from} at its prompt. The move stopped at: {why}. Move it by hand, or leave it on {from}."
            ),
            ["moved by hand", "leave it"],
            format!("the session stays on {from}"),
        ),
        Done::Failed(s, e, true) => ask(
            s,
            format!("Session {} on {machine} was not recovered", short(s)),
            format!("{e}. Look at its terminal; resume it by hand: foremain sessions open {s}"),
            ["resumed by hand", "leave it"],
            "the session stays where it is".into(),
        ),
        Done::Deferred(s, from, true) => ask(
            s,
            format!(
                "Session {} on {machine} is at its limit on account {from} and has background work running",
                short(s)
            ),
            "The keeper does not move a session whose background work is running: moving that work to the background keeps the session running there, and a resume on another account is then refused. Stop the work (or let it finish) and the keeper moves the session at its next pass.".into(),
            ["stopped the work", "wait for the reset"],
            "the session waits for its reset".into(),
        ),
        Done::EarlyAsk {
            account,
            used,
            sessions,
            shared,
        } => {
            let (title_end, why_do, done_option) = early_ask_text(*shared);
            ask(
                "",
                format!("Account {account} is at {used}% on {machine}: {title_end}"),
                format!("{sessions} session(s) run on it. {why_do} It never chooses usage credits."),
                [done_option, "wait for the reset"],
                "the sessions stop at the limit and wait for the reset".into(),
            )
        }
        _ => None,
    }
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

/// Raise the ask a pass's result calls for ([`ask_text`]).
fn raise_ask(ctx: &super::ctx::Ctx, d: &Done) {
    let Some(a) = ask_text(&ctx.machine, d) else {
        return;
    };
    let r = foremain_core::ask::Raise {
        harness: "claude-code".into(),
        session_id: a.session_id,
        session: "limit recovery".into(),
        machine: ctx.machine.clone(),
        repo: None,
        title: a.title,
        why: a.why,
        options: a.options,
        if_silent: a.if_silent,
        attribution: foremain_core::team::Attribution::default(),
        route: "self".into(),
    };
    if let Err(e) = super::asks::raise(&ctx.asks(), &r, ctx.now * 1000) {
        eprintln!("keeper: limit recovery ask: {e}");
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
    sign_in_kind(&ctx.user_config().or_default()).unwrap_or(os)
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
            let (argv, argv_exact) = argv_of(pid);
            Some(Live {
                session_id: e.session_id.clone(),
                tty,
                account: e.account.clone().unwrap_or_else(|| "default".into()),
                busy: e.status.as_deref() == Some("busy"),
                cwd: e.cwd.clone(),
                argv,
                argv_exact,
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
        raise_ask(ctx, d);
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

    /// Panes; after a resume line, each Enter shows the next screen of
    /// `script` (foreground command, text), and `/exit` shows `on_exit`
    /// when set.
    struct Fake {
        panes: Vec<(String, String, RefCell<String>, RefCell<String>)>,
        sent: RefCell<Vec<(String, Key)>>,
        script: RefCell<std::collections::VecDeque<(String, String)>>,
        armed: RefCell<bool>,
        on_exit: Option<String>,
        exiting: RefCell<bool>,
        /// How many `/exit`s end the client.
        exits: RefCell<u32>,
    }

    const PROMPT: &str = "────────────────────────────────────────\n❯ \n────────────────────────────────────────\n  ⏵⏵ bypass permissions on\n";

    fn screen(name: &str) -> String {
        std::fs::read_to_string(format!(
            "{}/../foremain-core/tests/fixtures/dialogs/{name}.txt",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap()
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
                script: RefCell::new([("claude".into(), PROMPT.into())].into()),
                armed: RefCell::new(false),
                on_exit: None,
                exiting: RefCell::new(false),
                exits: RefCell::new(u32::MAX),
            }
        }

        fn scripted(mut self, screens: &[(&str, String)]) -> Self {
            self.script = RefCell::new(
                screens
                    .iter()
                    .map(|(fg, t)| ((*fg).to_owned(), t.clone()))
                    .collect(),
            );
            self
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
            let p = self.panes.iter().find(|p| p.0 == id).unwrap();
            // /exit ends whatever screen the script was walking through.
            if matches!(key, Key::Text(t) if t == "/exit") {
                *self.armed.borrow_mut() = false;
            }
            match key {
                Key::Text(t) if t == "/exit" => match &self.on_exit {
                    Some(_) => *self.exiting.borrow_mut() = true,
                    None if *self.exits.borrow() > 0 => {
                        *self.exits.borrow_mut() -= 1;
                        *p.3.borrow_mut() = "bash".into();
                    }
                    None => {}
                },
                Key::Enter if *self.exiting.borrow() => {
                    *self.exiting.borrow_mut() = false;
                    *p.2.borrow_mut() = self.on_exit.clone().unwrap();
                }
                Key::Text(t) if t.contains(" --resume ") => {
                    *self.armed.borrow_mut() = true;
                }
                Key::Enter if *self.armed.borrow() => {
                    if let Some((fg, text)) = self.script.borrow_mut().pop_front() {
                        *p.3.borrow_mut() = fg;
                        *p.2.borrow_mut() = text;
                    }
                    if self.script.borrow().is_empty() || *p.3.borrow() == "bash" {
                        *self.armed.borrow_mut() = false;
                    }
                }
                Key::Enter if self.on_exit.as_deref() == Some(p.2.borrow().as_str()) => {
                    // "Stay": back at the prompt.
                    *p.2.borrow_mut() = PROMPT.into();
                }
                _ => {}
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
            cwd: "/srv/u/src/app".into(),
            argv: vec!["claude".into(), "--dangerously-skip-permissions".into()],
            argv_exact: true,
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
                Key::Up => "<up>".to_owned(),
                Key::Down => "<down>".to_owned(),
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

    fn moved(f: &Fake) -> Vec<Done> {
        let l = [live("s1", "/dev/pts/1", "default")];
        let rooms = [room("default", 100.0, 1), room("army", 6.0, 0)];
        pass(
            f,
            &l,
            &rooms,
            &mut Memo::default(),
            &opts(SignIn::PerDirectory),
        )
    }

    #[test]
    fn a_move_answers_the_trust_account_and_share_dialogs_and_reaches_the_prompt() {
        let f = Fake::new(&[("%1", "/dev/pts/1", MENU)]).scripted(&[
            ("claude", screen("folder-trust")),
            ("claude", screen("other-account")),
            ("claude", screen("share-confirm")),
            ("claude", screen("after-copy-prompt")),
        ]);
        assert_eq!(
            moved(&f),
            vec![Done::Resumed {
                session_id: "s1".into(),
                from: "default".into(),
                to: "army".into()
            }]
        );
        let t = texts(&f);
        let line = t.iter().position(|x| x.starts_with("export")).unwrap();
        assert!(
            f.sent.borrow().iter().any(|(_, k)| matches!(k, Key::Text(x)
                if x.contains("'--dangerously-skip-permissions' --resume 's1'"))),
            "{t:?}"
        );
        // trust: down, enter; account: down, down, enter; share: up, enter.
        assert_eq!(
            t[line + 2..line + 9],
            [
                "<down>", "<enter>", "<down>", "<down>", "<enter>", "<up>", "<enter>"
            ]
        );
        assert!(
            t.iter()
                .any(|x| x.starts_with("You stopped at a usage limit"))
        );
    }

    #[test]
    fn a_move_that_does_not_reach_a_prompt_is_put_back_on_the_old_account() {
        // A trust check for a folder that is not the session's own.
        let other = screen("folder-trust").replace("/srv/u/src/app", "/srv/u");
        let f = Fake::new(&[("%1", "/dev/pts/1", MENU)])
            .scripted(&[("claude", other), ("claude", PROMPT.into())]);
        let done = moved(&f);
        assert!(
            matches!(&done[..], [Done::MovedBack { to, from, why, .. }]
                if to == "army" && from == "default" && why.contains("not the session's own folder")),
            "{done:?}"
        );
        let resumes: Vec<String> = texts(&f)
            .into_iter()
            .filter(|x| x.starts_with("export") || x.starts_with("unset"))
            .collect();
        assert_eq!(resumes.len(), 2);
        assert!(
            resumes[0].starts_with("export CLAUDE_CONFIG_DIR"),
            "{resumes:?}"
        );
        assert!(
            resumes[1].starts_with("unset CLAUDE_CONFIG_DIR"),
            "{resumes:?}"
        );
        assert!(line("m", &done[0]).contains("it is back on default"));

        // The new account's projects/ has no such session: back at a shell.
        let f = Fake::new(&[("%1", "/dev/pts/1", MENU)]).scripted(&[
            (
                "bash",
                "No conversation found with session ID: s1\n$ ".into(),
            ),
            ("claude", PROMPT.into()),
        ]);
        assert!(matches!(&moved(&f)[..], [Done::MovedBack { .. }]));
        assert_eq!(f.foreground("%1").as_deref(), Some("claude"));
    }

    #[test]
    fn a_client_that_does_not_exit_is_never_typed_into() {
        // The resume lands at a limit menu and /exit does not end it: no
        // put-back line is typed into the running client.
        let mut f = Fake::new(&[("%1", "/dev/pts/1", MENU)]).scripted(&[("claude", MENU.into())]);
        f.exits = RefCell::new(1);
        let done = moved(&f);
        assert!(
            matches!(&done[..], [Done::Failed(_, e, _)] if e.contains("did not exit")),
            "{done:?}"
        );
        let resumes = texts(&f)
            .iter()
            .filter(|x| x.starts_with("export") || x.starts_with("unset"))
            .count();
        assert_eq!(resumes, 1);
    }

    #[test]
    fn an_unknown_screen_after_the_resume_is_not_a_prompt() {
        let login = "Select login method:\n\n ❯ 1. Claude account\n   2. Console account\n\n Enter to confirm · Esc to cancel\n";
        let f = Fake::new(&[("%1", "/dev/pts/1", MENU)])
            .scripted(&[("claude", login.into()), ("claude", PROMPT.into())]);
        let done = moved(&f);
        assert!(
            matches!(&done[..], [Done::MovedBack { why, .. }] if why.contains("no input prompt")),
            "{done:?}"
        );
        // The continue text went only to the session back at its prompt.
        assert_eq!(
            texts(&f)
                .iter()
                .filter(|x| x.starts_with("You stopped at a usage limit"))
                .count(),
            0
        );
    }

    #[test]
    fn a_move_and_put_back_that_both_fail_end_failed() {
        let gone = "No conversation found with session ID: s1\n$ ";
        let f = Fake::new(&[("%1", "/dev/pts/1", MENU)])
            .scripted(&[("bash", gone.into()), ("bash", gone.into())]);
        let done = moved(&f);
        assert!(
            matches!(&done[..], [Done::Failed(_, e, _)] if e.contains("failed too")),
            "{done:?}"
        );
    }

    #[test]
    fn an_unknown_flag_leaves_the_session_untouched() {
        let f = Fake::new(&[("%1", "/dev/pts/1", MENU)]);
        let mut l = live("s1", "/dev/pts/1", "default");
        l.argv = ["claude", "--tools", "Bash"].map(String::from).to_vec();
        let rooms = [room("default", 100.0, 1), room("army", 6.0, 0)];
        let done = pass(
            &f,
            &[l],
            &rooms,
            &mut Memo::default(),
            &opts(SignIn::PerDirectory),
        );
        assert!(
            matches!(&done[..], [Done::Failed(_, e, _)] if e.contains("--tools")),
            "{done:?}"
        );
        assert!(f.sent.borrow().is_empty());
    }

    #[test]
    fn a_move_failing_for_the_same_reason_asks_once_per_interval() {
        let f = Fake::new(&[("%1", "/dev/pts/1", MENU)]);
        let mut l = live("s1", "/dev/pts/1", "default");
        l.argv = ["claude", "--tools", "Bash"].map(String::from).to_vec();
        let rooms = [room("default", 100.0, 1), room("army", 6.0, 0)];
        let mut memo = Memo::default();
        let mut o = opts(SignIn::PerDirectory);
        let asks = |d: &[Done]| {
            d.iter()
                .filter(|d| matches!(d, Done::Failed(_, _, true)))
                .count()
        };
        assert_eq!(asks(&pass(&f, &[l.clone()], &rooms, &mut memo, &o)), 1);
        o.now += ACT_AGAIN_SECS + 1;
        let again = pass(&f, &[l.clone()], &rooms, &mut memo, &o);
        assert!(
            matches!(&again[..], [Done::Failed(_, _, false)]),
            "{again:?}"
        );
        o.now += ASK_AGAIN_SECS;
        assert_eq!(asks(&pass(&f, &[l], &rooms, &mut memo, &o)), 1);
    }

    #[test]
    fn a_move_put_back_again_asks_once_per_interval() {
        let mut memo = Memo::default();
        let mut o = opts(SignIn::PerDirectory);
        let l = [live("s1", "/dev/pts/1", "default")];
        let rooms = [room("default", 100.0, 1), room("army", 6.0, 0)];
        let back = |o: &Opts, memo: &mut Memo| {
            let other = screen("folder-trust").replace("/srv/u/src/app", "/srv/u");
            let f = Fake::new(&[("%1", "/dev/pts/1", MENU)])
                .scripted(&[("claude", other), ("claude", PROMPT.into())]);
            let done = pass(&f, &l, &rooms, memo, o);
            match &done[..] {
                [Done::MovedBack { ask, .. }] => *ask,
                _ => panic!("{done:?}"),
            }
        };
        assert!(back(&o, &mut memo), "the first move put back asks");
        o.now += ACT_AGAIN_SECS + 1;
        assert!(!back(&o, &mut memo), "asked again within ASK_AGAIN_SECS");
        o.now += ASK_AGAIN_SECS;
        assert!(back(&o, &mut memo), "asks again after ASK_AGAIN_SECS");
    }

    #[test]
    fn a_command_line_read_from_ps_with_a_value_is_not_moved() {
        let f = Fake::new(&[("%1", "/dev/pts/1", MENU)]);
        let mut l = live("s1", "/dev/pts/1", "default");
        l.argv = ["claude", "-n", "my", "lane"].map(String::from).to_vec();
        l.argv_exact = false;
        let rooms = [room("default", 100.0, 1), room("army", 6.0, 0)];
        let done = pass(
            &f,
            &[l],
            &rooms,
            &mut Memo::default(),
            &opts(SignIn::PerDirectory),
        );
        assert!(
            matches!(&done[..], [Done::Failed(_, e, true)] if e.contains("read from ps")),
            "{done:?}"
        );
        assert!(f.sent.borrow().is_empty());
    }

    #[test]
    fn a_session_with_background_work_stays_at_its_prompt() {
        let mut f = Fake::new(&[("%1", "/dev/pts/1", MENU)]);
        f.on_exit = Some(screen("background-work"));
        let done = moved(&f);
        // Stopped at its limit: deferred, and a person is asked once.
        assert_eq!(
            done,
            vec![Done::Deferred("s1".into(), "default".into(), true)]
        );
        let t = texts(&f);
        // "Stay", the third option; no resume line.
        assert_eq!(t[t.len() - 3..], ["<down>", "<down>", "<enter>"]);
        assert!(
            !t.iter()
                .any(|x| x.starts_with("export") || x.starts_with("unset"))
        );
        assert_eq!(f.foreground("%1").as_deref(), Some("claude"));
    }

    #[test]
    fn a_move_only_goes_to_an_account_sharing_the_sessions_projects() {
        let rooms = [
            room("default", 100.0, 1),
            room("army", 6.0, 0),
            room("gov", 1.0, 0),
            room("new", 0.0, 0),
        ];
        let projects = |d: &str| match d {
            "/h/.claude-acct-default" | "/h/.claude-acct-army" => {
                Some("/h/.claude/projects".into())
            }
            "/h/.claude-acct-gov" => Some("/h/.claude-acct-gov/projects".into()),
            _ => None,
        };
        let names = |r: Vec<Room>| r.into_iter().map(|r| r.name).collect::<Vec<_>>();
        assert_eq!(
            names(rooms_sharing(&rooms, "default", projects)),
            ["default", "army", "new"]
        );
        assert_eq!(
            names(rooms_sharing(&rooms, "gov", projects)),
            ["gov", "new"]
        );
        assert_eq!(names(rooms_sharing(&rooms, "other", projects)).len(), 4);
    }

    #[test]
    fn a_nearly_full_account_with_nowhere_to_go_is_asked_about_once_early() {
        let none = |_: &str| None;
        let p = Policy::default();
        // Another account has room: no ask.
        let rooms = [room("default", 82.0, 3), room("army", 10.0, 0)];
        assert_eq!(early_asks(&rooms, SignIn::PerDirectory, &p, none), []);
        // Every other account is past the ceiling, or keeps its own projects/.
        let rooms = [
            room("default", 82.0, 3),
            room("army", 91.0, 1),
            room("gov", 0.0, 0),
        ];
        let split = |d: &str| {
            Some(std::path::PathBuf::from(if d.ends_with("gov") {
                "/b"
            } else {
                "/a"
            }))
        };
        assert_eq!(
            early_asks(&rooms, SignIn::PerDirectory, &p, split),
            // army can still move to default (82% is under the ceiling).
            [("default".to_owned(), 82.0, 3)]
        );
        // Under 80%, or with no sessions: no ask.
        let rooms = [room("default", 79.0, 3), room("idle", 85.0, 0)];
        assert_eq!(early_asks(&rooms, SignIn::Shared, &p, none), []);
        // A shared sign-in has no other account to move to.
        let rooms = [room("default", 80.0, 2)];
        assert_eq!(early_asks(&rooms, SignIn::Shared, &p, none).len(), 1);
        // pass raises it once per ASK_AGAIN_SECS.
        let f = Fake::new(&[]);
        let mut memo = Memo::default();
        let o = opts(SignIn::Shared);
        let done = pass(&f, &[], &rooms, &mut memo, &o);
        assert_eq!(
            done,
            vec![Done::EarlyAsk {
                account: "default".into(),
                used: 80,
                sessions: 2,
                shared: true
            }]
        );
        // A shared sign-in: /login, never another account directory.
        let shared = line("m", &done[0]);
        assert!(shared.contains("(/login) before it fills"), "{shared}");
        assert!(!shared.contains("accounts add"), "{shared}");
        assert!(early_ask_text(true).1.contains("/login"));
        assert_eq!(early_ask_text(true).2, "signed in");
        let per_dir = line(
            "m",
            &Done::EarlyAsk {
                account: "default".into(),
                used: 80,
                sessions: 2,
                shared: false,
            },
        );
        assert!(per_dir.contains("accounts add"), "{per_dir}");
        assert!(!early_ask_text(false).1.contains("/login"));
        // The asks: one per kind that needs a person, none otherwise.
        let a = ask_text("m", &done[0]).unwrap();
        assert!(
            a.title.contains("/login") || a.why.contains("/login"),
            "{a:?}"
        );
        assert_eq!(a.options, ["signed in", "wait for the reset"]);
        let failed = ask_text(
            "m",
            &Done::Failed("s1".into(), "no input prompt".into(), true),
        )
        .unwrap();
        assert!(
            failed.why.contains("foremain sessions open s1"),
            "{failed:?}"
        );
        assert!(ask_text("m", &Done::Deferred("s1".into(), "a".into(), true)).is_some());
        assert_eq!(
            ask_text("m", &Done::Deferred("s1".into(), "a".into(), false)),
            None
        );
        assert_eq!(ask_text("m", &Done::Continued("s1".into())), None);
        // A failure already asked about within the interval asks nothing.
        assert_eq!(
            ask_text("m", &Done::Failed("s1".into(), "x".into(), false)),
            None
        );
        assert_eq!(pass(&f, &[], &rooms, &mut memo, &o), []);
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
