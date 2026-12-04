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
use std::path::Path;
use std::time::Duration;

use foremain_core::capacity::{self, Action, Key, Lane, Policy, Room, SignIn};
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
    for l in live {
        let Some(id) = pane_of(l) else { continue };
        let stop = capacity::detect(&p.text(&id));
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
pub fn policy_words(config_dir: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(config_dir.join("foremain/config.yaml")).unwrap_or_default();
    let v: serde_norway::Value = serde_norway::from_str(&text).unwrap_or(serde_norway::Value::Null);
    v.get("capacity")
        .and_then(|c| c.get("policy"))
        .and_then(serde_norway::Value::as_sequence)
        .map_or_default(|s| {
            s.iter()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect()
        })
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
            let tty = run("ps", &["-o", "tty=", "-p", &pid.to_string()])?
                .trim()
                .to_owned();
            (!tty.is_empty() && tty != "??").then(|| Live {
                session_id: e.session_id.clone(),
                tty: format!("/dev/{tty}"),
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
        sign_in: if cfg!(target_os = "macos") {
            SignIn::Shared
        } else {
            SignIn::PerDirectory
        },
        policy: Policy::default(),
        balance: words.iter().any(|w| w == "balance-accounts"),
        now: ctx.now,
        settle: Duration::from_secs(20),
    };
    let done = if cfg!(target_os = "macos") {
        pass(&Iterm, &live, &rooms, &mut memo, &o)
    } else {
        pass(&Tmux, &live, &rooms, &mut memo, &o)
    };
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
}
