//! Capacity awareness (design 31): limit recovery.
//!
//! A session that hits an account's usage limit stops at the harness's
//! limit menu and waits there until a person acts. This module decides,
//! from what the panes and the accounts show, what to do instead: resume
//! the same session on another account with room, ask the person to sign
//! in to another account where the machine has one shared sign-in, then
//! dismiss each menu and send "continue", and move sessions off an account
//! before it fills.
//!
//! **Rule:** nothing here ever spends money. The only keys this module can
//! produce are Escape, Enter and the fixed texts below, and
//! [`keys_are_free`] refuses any sequence that could pick a paid option
//! (a menu digit, an arrow, or text naming credits or usage add-ons).
//! The model is pure: reading panes and sending keys is the keeper's work.

use serde::{Deserialize, Serialize};

/// Words of Claude Code's limit menu and notice.
const MENU_MARKERS: &[&str] = &[
    "Stop and wait for limit to reset",
    "Switch to usage credits",
    "/usage-credits",
];
const NOTICE_MARKERS: &[&str] = &["You've hit your", "You have hit your"];

/// How many of a pane's last lines are read.
pub const PANE_TAIL: usize = 30;

/// A session found stopped at a usage limit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LimitStop {
    /// The limit menu is on screen and waits for a key.
    pub menu: bool,
    /// The limit's words, e.g. `weekly limit`.
    pub limit: String,
    /// When it resets, as the harness wrote it.
    pub resets: Option<String>,
}

/// Read the last [`PANE_TAIL`] lines of a pane (or a transcript's last
/// notice) for a limit stop.
pub fn detect(text: &str) -> Option<LimitStop> {
    let lines: Vec<&str> = text.lines().collect();
    let tail = &lines[lines.len().saturating_sub(PANE_TAIL)..];
    let menu = tail
        .iter()
        .any(|l| MENU_MARKERS.iter().any(|m| l.contains(m)));
    let notice = tail
        .iter()
        .rev()
        .find(|l| NOTICE_MARKERS.iter().any(|m| l.contains(m)));
    if !menu && notice.is_none() {
        return None;
    }
    let (limit, resets) = notice.map_or((String::from("usage limit"), None), |l| {
        let after = NOTICE_MARKERS
            .iter()
            .find_map(|m| l.split_once(m).map(|(_, r)| r))
            .unwrap_or("");
        let (lim, rest) = after.split_once('·').unwrap_or((after, ""));
        let resets = rest
            .trim()
            .strip_prefix("resets")
            .map(|r| r.trim().trim_end_matches('│').trim().to_owned())
            .filter(|r| !r.is_empty());
        (lim.trim().to_owned(), resets)
    });
    Some(LimitStop {
        menu,
        limit: if limit.is_empty() {
            "usage limit".into()
        } else {
            limit
        },
        resets,
    })
}

/// How a machine signs a harness in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SignIn {
    /// Each config directory holds its own sign-in (`~/.claude-acct-<name>`
    /// on Linux): a session can be resumed under another directory.
    PerDirectory,
    /// One sign-in shared by every directory (the macOS keychain): only a
    /// person's `/login` changes the account.
    Shared,
}

/// One account on one machine, as the accounts view reads it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Room {
    /// Its short name (`default`, `<name>` of `~/.claude-acct-<name>`).
    pub name: String,
    /// Its config directory.
    pub dir: String,
    /// The fullest limit's used percent, when read.
    pub used_percent: Option<f64>,
    /// A limit is used up.
    pub maxed: bool,
    /// Live sessions on it.
    pub sessions: usize,
}

/// A session and where it stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lane {
    /// Session id.
    pub session_id: String,
    /// The account it runs on.
    pub account: String,
    /// Stopped at a limit, when it is.
    pub stop: Option<LimitStop>,
    /// A lead or reviewer: moved last, kept headroom for.
    pub lead: bool,
}

/// The policy knobs (design 31.3).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Policy {
    /// An account at or above this percent is not a target.
    pub ceiling: f64,
    /// Sessions are moved off an account at or above this percent before
    /// it fills.
    pub preempt_at: f64,
    /// An account carrying this many live sessions is not a target.
    pub lane_cap: usize,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            ceiling: 90.0,
            preempt_at: 95.0,
            lane_cap: 12,
        }
    }
}

/// One step of a recovery plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case")]
pub enum Action {
    /// Stop the session at the menu, then resume the same session id under
    /// the other account's config directory.
    Resume {
        /// Session id.
        session_id: String,
        /// The full account.
        from: String,
        /// The account with room.
        to: String,
        /// Its config directory.
        to_dir: String,
    },
    /// Move a running session off an account about to fill, at its next
    /// quiet moment, the same way as [`Action::Resume`].
    Move {
        /// Session id.
        session_id: String,
        /// The filling account.
        from: String,
        /// The account with room.
        to: String,
        /// Its config directory.
        to_dir: String,
    },
    /// Ask the person once to sign in to another account (shared sign-in).
    AskSignIn {
        /// The full account.
        from: String,
        /// Sessions waiting on it.
        waiting: Vec<String>,
    },
    /// Dismiss the menu and send [`CONTINUE`]: the sign-in has room again.
    Continue {
        /// Session id.
        session_id: String,
    },
    /// Nowhere to go: the session waits for its reset.
    Wait {
        /// Session id.
        session_id: String,
        /// Why.
        why: String,
    },
}

/// What a resumed or continued session is told.
pub const CONTINUE: &str = "You stopped at a usage limit and now run on an account with room. No usage credits, ever. Continue where you left off; redo the last step if it did not finish, and re-check what your helpers were doing.";

impl Room {
    /// Its percent used (100 when not read) and its sessions, for
    /// [`by_room`].
    fn use_of(&self) -> (f64, usize) {
        (self.used_percent.unwrap_or(100.0), self.sessions)
    }
}

/// Whether `r` has room under `p`: read, under the ceiling, under the lane
/// cap and not used up.
pub fn has_room(r: &Room, p: &Policy) -> bool {
    !r.maxed && r.used_percent.is_some_and(|u| u < p.ceiling) && r.sessions < p.lane_cap
}

/// The account with the most room: under the ceiling and the lane cap, not
/// maxed, first by [`by_room`]. `None` when no account has room (an account
/// whose usage was not read has none). For a new unattended run,
/// such as the daily review (design 15.10).
pub fn most_room<'a>(rooms: &'a [Room], policy: &Policy) -> Option<&'a Room> {
    rooms
        .iter()
        .filter(|r| has_room(r, policy))
        .min_by(|a, b| by_room(a.use_of(), b.use_of()))
}

/// Under this percent used, an account's live sessions decide between
/// accounts, not its usage.
pub const SPREAD_BELOW_PCT: f64 = 60.0;

/// Which of two accounts with room, each its percent used and its live
/// sessions, takes the next session first: one under [`SPREAD_BELOW_PCT`]
/// before one past it; under it the one with fewest sessions, then least
/// used; past it the least used, then fewest sessions. Usage lags the
/// sessions that cause it, so ordering by usage alone puts every start of a
/// busy hour on one account.
pub fn by_room(a: (f64, usize), b: (f64, usize)) -> std::cmp::Ordering {
    let past = |u: f64| u >= SPREAD_BELOW_PCT;
    let (used, sessions) = (a.0.total_cmp(&b.0), a.1.cmp(&b.1));
    past(a.0).cmp(&past(b.0)).then(if past(a.0) {
        used.then(sessions)
    } else {
        sessions.then(used)
    })
}

/// The recovery plan for one machine. `signed_in_has_room` says, for a
/// shared sign-in, whether the account signed in now has room (after a
/// person's `/login`).
pub fn plan(
    lanes: &[Lane],
    rooms: &[Room],
    sign_in: SignIn,
    signed_in_has_room: bool,
    policy: &Policy,
) -> Vec<Action> {
    let mut out = Vec::new();
    let stopped: Vec<&Lane> = lanes.iter().filter(|l| l.stop.is_some()).collect();
    match sign_in {
        SignIn::Shared => {
            if signed_in_has_room {
                out.extend(stopped.iter().map(|l| Action::Continue {
                    session_id: l.session_id.clone(),
                }));
            } else if !stopped.is_empty() {
                let mut by_acct: std::collections::BTreeMap<&str, Vec<String>> =
                    std::collections::BTreeMap::new();
                for l in &stopped {
                    by_acct
                        .entry(l.account.as_str())
                        .or_default()
                        .push(l.session_id.clone());
                }
                for (from, waiting) in by_acct {
                    out.push(Action::AskSignIn {
                        from: from.to_owned(),
                        waiting,
                    });
                }
            }
        }
        SignIn::PerDirectory => {
            let mut load: Vec<Room> = rooms.to_vec();
            // Stopped sessions first, then running ones on a filling account,
            // workers before leads.
            let filling = |a: &str| {
                rooms.iter().any(|r| {
                    r.name == a
                        && (r.maxed || r.used_percent.is_some_and(|u| u >= policy.preempt_at))
                })
            };
            let mut movers: Vec<(&Lane, bool)> = stopped.iter().map(|l| (*l, true)).collect();
            let mut running: Vec<&Lane> = lanes
                .iter()
                .filter(|l| l.stop.is_none() && filling(&l.account))
                .collect();
            running.sort_by_key(|l| l.lead);
            movers.extend(running.into_iter().map(|l| (l, false)));
            for (l, is_stopped) in movers {
                let target = load
                    .iter_mut()
                    .filter(|r| r.name != l.account && has_room(r, policy))
                    .min_by(|a, b| by_room(a.use_of(), b.use_of()));
                match target {
                    Some(t) => {
                        t.sessions += 1;
                        let (session_id, from, to, to_dir) = (
                            l.session_id.clone(),
                            l.account.clone(),
                            t.name.clone(),
                            t.dir.clone(),
                        );
                        out.push(if is_stopped {
                            Action::Resume {
                                session_id,
                                from,
                                to,
                                to_dir,
                            }
                        } else {
                            Action::Move {
                                session_id,
                                from,
                                to,
                                to_dir,
                            }
                        });
                    }
                    None if is_stopped => out.push(Action::Wait {
                        session_id: l.session_id.clone(),
                        why: format!(
                            "no account under {:.0}% with fewer than {} sessions",
                            policy.ceiling, policy.lane_cap
                        ),
                    }),
                    None => {}
                }
            }
        }
    }
    out
}

/// One key or text sent to a session's terminal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "key", content = "text", rename_all = "kebab-case")]
pub enum Key {
    /// Escape: closes the limit menu without choosing an option.
    Escape,
    /// Enter.
    Enter,
    /// The up arrow; only in the answer to a known dialog ([`answer`]).
    Up,
    /// The down arrow; only in the answer to a known dialog ([`answer`]).
    Down,
    /// Literal text.
    Text(String),
}

/// The keys that take a session out of the limit menu (or an idle prompt)
/// and ask it to go on.
pub fn continue_keys(at_menu: bool) -> Vec<Key> {
    let mut k = Vec::new();
    if at_menu {
        k.push(Key::Escape);
    }
    k.push(Key::Text(CONTINUE.into()));
    k.push(Key::Enter);
    k
}

/// The keys that end a session's client so it can be resumed elsewhere:
/// out of the menu, then `/exit`.
pub fn exit_keys(at_menu: bool) -> Vec<Key> {
    let mut k = Vec::new();
    if at_menu {
        k.push(Key::Escape);
    }
    k.push(Key::Text("/exit".into()));
    k.push(Key::Enter);
    k
}

/// The shell line that resumes `session_id` under `dir`.
pub fn resume_line(dir: &str, session_id: &str, default_dir: bool) -> String {
    let q = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
    if default_dir {
        format!("unset CLAUDE_CONFIG_DIR; claude --resume {}", q(session_id))
    } else {
        format!(
            "export CLAUDE_CONFIG_DIR={}; claude --resume {}",
            q(dir),
            q(session_id)
        )
    }
}

/// Words that name a paid option; text containing one is never sent.
const PAID: &[&str] = &[
    "credit",
    "usage-credits",
    "extra usage",
    "extra-usage",
    "add funds",
    "upgrade",
    "billing",
    "purchase",
    "buy",
];

/// True when no key in the sequence could choose a paid option: no menu
/// digit or arrow (the menu's paid choice is reached by either), and no
/// text naming credits, funds, upgrades or purchases, except the fixed
/// [`CONTINUE`] text, which forbids them.
pub fn keys_are_free(keys: &[Key]) -> bool {
    keys.iter().all(|k| match k {
        Key::Escape | Key::Enter => true,
        Key::Up | Key::Down => false,
        Key::Text(t) if t == CONTINUE => true,
        Key::Text(t) => {
            let low = t.to_lowercase();
            let digit_or_arrow =
                t.trim().chars().all(|c| c.is_ascii_digit()) || t.contains('\u{1b}');
            !digit_or_arrow && !PAID.iter().any(|p| low.contains(p))
        }
    })
}

/// A dialog Claude Code stops at while a session moves between accounts
/// (design 31.3): each is recognised by its text and answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dialog {
    /// "This session belongs to another account": answered "Copy to
    /// <account> and continue".
    OtherAccount,
    /// The confirmation after the copy ("Copy this session to
    /// <account>?"), whose default is "Go Back": answered "Continue".
    ShareConfirm,
    /// The folder-trust check: answered "Yes, I trust this folder" only
    /// for the session's own folder, never for the home folder.
    FolderTrust {
        /// The folder the dialog names.
        path: String,
        /// The dialog says it is the home folder.
        home: bool,
    },
    /// "Background work is running" on `/exit`: answered "Stay", and the
    /// move waits. "Move to background and exit" keeps the session running
    /// detached, and a resume elsewhere is then refused ("That session is
    /// running in the background"); "Exit and stop tasks" kills its work.
    BackgroundWork,
}

impl Dialog {
    /// The start of the option that answers it.
    pub fn answer_label(&self) -> &'static str {
        match self {
            Dialog::OtherAccount => "copy to",
            Dialog::ShareConfirm => "continue",
            Dialog::FolderTrust { .. } => "yes, i trust this folder",
            Dialog::BackgroundWork => "stay",
        }
    }
}

/// The part of a pane that can hold a dialog: the lines below its last
/// horizontal rule (`─` or `▔`), when they end in a menu footer ("enter
/// to confirm"). Text above that rule is the transcript, which can quote a
/// dialog's words without showing the dialog.
fn dialog_region(text: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    let rule = |l: &str| {
        let t = l.trim();
        t.chars().count() >= 20 && t.chars().all(|c| c == '─' || c == '▔')
    };
    let start = lines.iter().rposition(|l| rule(l))? + 1;
    let region = lines[start..].join("\n");
    region
        .to_lowercase()
        .contains("enter to confirm")
        .then_some(region)
}

/// The dialog a pane's text shows, if any: read only from the region below
/// the pane's last rule ([`dialog_region`]).
pub fn detect_dialog(text: &str) -> Option<Dialog> {
    let region = dialog_region(text)?;
    let low = region.to_lowercase();
    if low.contains("background work is running") {
        return Some(Dialog::BackgroundWork);
    }
    if low.contains("belongs to another account") {
        return Some(Dialog::OtherAccount);
    }
    if low.contains("yes, i trust this folder") {
        let lines: Vec<&str> = region.lines().collect();
        let path = lines
            .iter()
            .position(|l| l.trim() == "Accessing workspace:")
            .map_or_default(|i| {
                // A narrow window cuts a long path over several lines.
                lines[i + 1..]
                    .iter()
                    .map(|l| l.trim())
                    .skip_while(|l| l.is_empty())
                    .take_while(|l| !l.is_empty())
                    .collect::<String>()
            });
        return Some(Dialog::FolderTrust {
            path,
            home: low.contains("this is your home folder"),
        });
    }
    let options = options(&region).map_or_default(|(o, _)| o);
    let has = |w: &str| options.iter().any(|o| o.starts_with(w));
    if low.contains("copy this session to") && has("continue") && has("go back") {
        return Some(Dialog::ShareConfirm);
    }
    None
}

/// The options of the menu a pane shows, lowercased and without the
/// highlight mark or numbering, and the index of the highlighted one: the
/// run of non-blank lines around the last line marked `❯`.
fn options(text: &str) -> Option<(Vec<String>, usize)> {
    let lines: Vec<&str> = text.lines().collect();
    let sel = lines
        .iter()
        .rposition(|l| l.trim_start().starts_with('❯'))?;
    let blank = |l: &str| l.trim().is_empty();
    let mut start = sel;
    while start > 0 && !blank(lines[start - 1]) {
        start -= 1;
    }
    let mut end = sel;
    while end + 1 < lines.len() && !blank(lines[end + 1]) {
        end += 1;
    }
    let clean = |l: &str| {
        let t = l.trim().trim_start_matches('❯').trim();
        let t = t
            .split_once(". ")
            .filter(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
            .map_or(t, |(_, rest)| rest);
        t.to_lowercase()
    };
    let opts: Vec<String> = lines[start..=end].iter().map(|l| clean(l)).collect();
    Some((opts, sel - start))
}

/// The keys that answer `dialog` in `text`: arrows to its answer, then
/// Enter. `None` when the menu has no such option, or when the dialog's
/// text names anything paid.
pub fn answer(dialog: &Dialog, text: &str) -> Option<Vec<Key>> {
    let region = dialog_region(text)?;
    let low = region.to_lowercase();
    if PAID.iter().any(|p| low.contains(p)) {
        return None;
    }
    let (opts, sel) = options(&region)?;
    let want = opts
        .iter()
        .position(|o| o.starts_with(dialog.answer_label()))?;
    let mut keys = Vec::new();
    let step = if want > sel { Key::Down } else { Key::Up };
    for _ in 0..want.abs_diff(sel) {
        keys.push(step.clone());
    }
    keys.push(Key::Enter);
    Some(keys)
}

/// Flags of Claude Code that take no value and are carried into a resume.
const CARRY_BOOL: &[&str] = &[
    "--dangerously-skip-permissions",
    "--allow-dangerously-skip-permissions",
    "--verbose",
    "--strict-mcp-config",
    "--ide",
];
/// Flags that take one value and are carried with it.
const CARRY_ONE: &[&str] = &[
    "--model",
    "--fallback-model",
    "--permission-mode",
    "--append-system-prompt",
    "--system-prompt",
    "--settings",
    "--setting-sources",
    "--agents",
    "--agent",
    "--name",
    "-n",
    "--effort",
    "--plugin-dir",
];
/// Flags that take one or more values (every following word that is not a
/// flag) and are carried with them.
const CARRY_MANY: &[&str] = &[
    "--add-dir",
    "--allowedTools",
    "--allowed-tools",
    "--disallowedTools",
    "--disallowed-tools",
    "--mcp-config",
];
/// Flags a resume replaces or must not repeat, with an optional value
/// (`--resume`, `--session-id`) or none.
const DROP_OPT_VALUE: &[&str] = &["--resume", "-r", "--session-id"];
const DROP: &[&str] = &["--continue", "-c", "--print", "-p", "--fork-session"];

/// The flags of a session's command line to carry into its resume, without
/// the program, `--resume`, `--continue`, `--session-id`, `--print` or a
/// prompt. Only flags this function knows are carried; any other flag is
/// an error, since guessing whether it takes a value could turn the resume
/// into a different command (a new session, a prompt sent again).
pub fn resume_flags(argv: &[String]) -> Result<Vec<String>, String> {
    let mut rest = argv.iter().skip(1).peekable();
    // A node or bun launcher: skip the script it runs.
    if argv
        .first()
        .is_some_and(|a| a.ends_with("node") || a.ends_with("bun"))
    {
        rest.next();
    }
    let is_flag = |a: &str| a.starts_with('-') && a.len() > 1;
    let mut out = Vec::new();
    while let Some(a) = rest.next() {
        if !is_flag(a) {
            // A prompt, which a resume must not send again.
            continue;
        }
        let (name, inline) = match a.split_once('=') {
            Some((n, _)) => (n, true),
            None => (a.as_str(), false),
        };
        if DROP.contains(&name) {
        } else if DROP_OPT_VALUE.contains(&name) {
            if !inline && rest.peek().is_some_and(|n| !is_flag(n)) {
                rest.next();
            }
        } else if CARRY_BOOL.contains(&name) {
            out.push(a.clone());
        } else if CARRY_ONE.contains(&name) {
            out.push(a.clone());
            if !inline {
                let v = rest
                    .next()
                    .filter(|v| !is_flag(v))
                    .ok_or_else(|| format!("{name} has no value"))?;
                out.push(v.clone());
            }
        } else if CARRY_MANY.contains(&name) {
            out.push(a.clone());
            if !inline {
                let mut any = false;
                while let Some(v) = rest.next_if(|v| !is_flag(v)) {
                    out.push(v.clone());
                    any = true;
                }
                if !any {
                    return Err(format!("{name} has no value"));
                }
            }
        } else {
            return Err(format!(
                "its command line has the flag {name}, which the keeper does not know how to carry"
            ));
        }
    }
    Ok(out)
}

/// [`resume_flags`] for a command line read from `ps` (macOS), which joins
/// the words with spaces: a value holding a space cannot be told from the
/// next word there, so any word after the program that is not a flag stops
/// the move. Flags written `--flag=value` without spaces still carry.
pub fn resume_flags_from_ps(argv: &[String]) -> Result<Vec<String>, String> {
    let launcher = argv
        .first()
        .is_some_and(|a| a.ends_with("node") || a.ends_with("bun"));
    let skip = if launcher { 2 } else { 1 };
    if let Some(w) = argv
        .iter()
        .skip(skip)
        .find(|a| !(a.starts_with('-') && a.len() > 1))
    {
        return Err(format!(
            "its command line was read from ps, where the word {w:?} cannot be told apart from part of a value with a space; start it with --flag=value forms"
        ));
    }
    resume_flags(argv)
}

/// Whether a pane shows Claude Code's input prompt and nothing over it:
/// the `❯` line between the last two horizontal rules (the upper one may
/// carry the session's name), and no menu footer below them.
pub fn at_prompt(text: &str) -> bool {
    prompt_text(text).is_some()
}

/// The lines of Claude Code's input line in a pane's `lines`, from the one
/// with `❯` to the rule under it; `None` when the pane is not at its
/// prompt.
fn input_lines(lines: &[&str]) -> Option<std::ops::Range<usize>> {
    let rule = |l: &str| {
        let t = l.trim();
        t.chars().count() >= 20 && t.starts_with('─') && t.ends_with('─')
    };
    let plain = |l: &str| {
        let t = l.trim();
        t.chars().count() >= 20 && t.chars().all(|c| c == '─')
    };
    let lower = lines.iter().rposition(|l| plain(l))?;
    let upper = lines[..lower].iter().rposition(|l| rule(l))?;
    let first = lines[upper + 1..lower]
        .iter()
        .position(|l| l.trim_start().starts_with('❯'))?;
    let below = lines[lower + 1..].join("\n").to_lowercase();
    if below.contains("enter to confirm") || below.contains("esc to cancel") {
        return None;
    }
    Some(upper + 1 + first..lower)
}

/// The text in Claude Code's input line, empty when nothing is typed;
/// `None` when the pane is not at its prompt ([`at_prompt`]). A suggestion
/// the client shows in the line reads as typed text here; see
/// [`typed_text`].
pub fn prompt_text(text: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    let input = input_lines(&lines)?;
    Some(
        lines[input]
            .iter()
            .map(|l| l.trim().trim_start_matches('❯').trim())
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
    )
}

/// `styled` without its escape sequences (`ESC [ ... final`).
pub fn unstyled(styled: &str) -> String {
    let mut out = String::with_capacity(styled.len());
    let mut chars = styled.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            for d in chars.by_ref() {
                if ('@'..='~').contains(&d) {
                    break;
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// [`prompt_text`] for a pane's text with its styles as escape sequences
/// (tmux `capture-pane -e`), without what is drawn dim (SGR 2). The client
/// draws its suggestion dim, in an empty line or after a typed start, and
/// typing replaces it; what a person typed is drawn plain.
pub fn typed_text(styled: &str) -> Option<String> {
    let lines: Vec<&str> = styled.lines().collect();
    let plain: Vec<String> = lines.iter().map(|l| unstyled(l)).collect();
    let refs: Vec<&str> = plain.iter().map(String::as_str).collect();
    let input = input_lines(&refs)?;
    Some(
        lines[input]
            .iter()
            .map(|l| undimmed(l))
            .map(|l| l.trim().trim_start_matches('❯').trim().to_owned())
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
    )
}

/// The characters of `line` not drawn dim, without escape sequences.
fn undimmed(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut dim = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            let mut params = String::new();
            let mut last = ' ';
            for d in chars.by_ref() {
                if ('@'..='~').contains(&d) {
                    last = d;
                    break;
                }
                params.push(d);
            }
            if last == 'm' {
                dim = dim_after(dim, &params);
            }
            continue;
        }
        if !dim {
            out.push(c);
        }
    }
    out
}

/// The dim attribute after one SGR sequence with `params`, from `dim`
/// before it. The colour arguments of 38, 48 and 58 are skipped.
fn dim_after(mut dim: bool, params: &str) -> bool {
    let ps: Vec<&str> = params.split(';').collect();
    let mut k = 0;
    while k < ps.len() {
        match ps[k] {
            "38" | "48" | "58" => {
                k += if ps.get(k + 1) == Some(&"5") { 3 } else { 5 };
                continue;
            }
            "" | "0" | "22" => dim = false,
            "2" => dim = true,
            _ => {}
        }
        k += 1;
    }
    dim
}

/// [`resume_line`] carrying the session's own flags.
pub fn resume_line_with(
    dir: &str,
    session_id: &str,
    default_dir: bool,
    flags: &[String],
) -> String {
    let q = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
    let mut line = resume_line(dir, session_id, default_dir);
    if !flags.is_empty() {
        let flags: Vec<String> = flags.iter().map(|f| q(f)).collect();
        line = line.replacen(
            "claude --resume",
            &format!("claude {} --resume", flags.join(" ")),
            1,
        );
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Claude Code's limit menu as it appeared on 4 Dec 2026.
    const MENU: &str = "⏺ Working on the audit\n\n You've hit your weekly limit · resets Dec 8 at 7am (Europe/Berlin)\n\n What do you want to do?\n\n ❯ 1. Stop and wait for limit to reset\n   2. Wait until Dec 8\n   3. Switch to usage credits\n\n Enter to confirm · Esc to cancel · /usage-credits to learn more\n";

    fn lane(id: &str, acct: &str, stop: bool) -> Lane {
        Lane {
            session_id: id.into(),
            account: acct.into(),
            stop: stop.then(|| detect(MENU).unwrap()),
            lead: false,
        }
    }

    fn room(name: &str, used: f64, sessions: usize) -> Room {
        Room {
            name: name.into(),
            dir: format!("/h/.claude-acct-{name}"),
            used_percent: Some(used),
            maxed: used >= 100.0,
            sessions,
        }
    }

    #[test]
    fn under_sixty_percent_the_account_with_fewest_sessions_goes_first() {
        use std::cmp::Ordering::{Greater, Less};
        let order = |a, b| by_room(a, b);
        // 15 sessions on the least used account, none on the other.
        assert_eq!(order((11.0, 0), (4.0, 15)), Less);
        // One past 60% waits behind one under it, whatever their sessions.
        assert_eq!(order((61.0, 0), (59.0, 9)), Greater);
        // Both past it: the least used.
        assert_eq!(order((70.0, 3), (65.0, 8)), Greater);
        // Equal sessions under it: the least used.
        assert_eq!(order((30.0, 2), (20.0, 2)), Greater);
    }

    #[test]
    fn most_room_is_the_least_loaded_account_under_ceiling_and_cap() {
        let p = Policy::default();
        let rooms = [
            room("default", 92.0, 1),
            room("a", 40.0, 2),
            room("b", 10.0, 12),
            room("c", 40.0, 1),
        ];
        assert_eq!(most_room(&rooms, &p).map(|r| r.name.as_str()), Some("c"));
        let unread = Room {
            used_percent: None,
            ..room("d", 0.0, 0)
        };
        assert_eq!(most_room(&[room("default", 95.0, 0), unread], &p), None);
    }

    #[test]
    fn the_menu_and_the_notice_are_detected() {
        let s = detect(MENU).unwrap();
        assert!(s.menu);
        assert_eq!(s.limit, "weekly limit");
        assert_eq!(s.resets.as_deref(), Some("Dec 8 at 7am (Europe/Berlin)"));
        let n =
            detect("x\nYou've hit your 5-hour limit · resets 5:30pm (Europe/Berlin)\n").unwrap();
        assert!(!n.menu);
        assert_eq!(n.limit, "5-hour limit");
        assert_eq!(detect("❯ \n  ⏵⏵ bypass permissions on\n"), None);
        // A notice scrolled out of the last 30 lines is history, not a stop.
        let old = format!("You've hit your weekly limit\n{}", "line\n".repeat(40));
        assert_eq!(detect(&old), None);
    }

    #[test]
    fn per_directory_resumes_on_the_emptiest_account_under_the_ceiling() {
        let rooms = [
            room("default", 100.0, 5),
            room("army", 6.0, 10),
            room("dd", 5.0, 12),
            room("travel", 100.0, 0),
        ];
        let lanes = [lane("s1", "default", true), lane("s2", "default", true)];
        let p = plan(
            &lanes,
            &rooms,
            SignIn::PerDirectory,
            false,
            &Policy::default(),
        );
        // dd is emptier but at the lane cap; travel is full.
        assert_eq!(
            p,
            vec![
                Action::Resume {
                    session_id: "s1".into(),
                    from: "default".into(),
                    to: "army".into(),
                    to_dir: "/h/.claude-acct-army".into()
                },
                Action::Resume {
                    session_id: "s2".into(),
                    from: "default".into(),
                    to: "army".into(),
                    to_dir: "/h/.claude-acct-army".into()
                },
            ]
        );
    }

    #[test]
    fn nowhere_to_go_means_wait_never_pay() {
        let rooms = [room("default", 100.0, 5), room("travel", 100.0, 0)];
        let p = plan(
            &[lane("s1", "default", true)],
            &rooms,
            SignIn::PerDirectory,
            false,
            &Policy::default(),
        );
        assert!(matches!(&p[0], Action::Wait { session_id, .. } if session_id == "s1"));
    }

    #[test]
    fn sessions_leave_an_account_at_95_percent_before_it_fills_leads_last() {
        let rooms = [room("default", 96.0, 3), room("army", 10.0, 0)];
        let mut lead = lane("lead", "default", false);
        lead.lead = true;
        let lanes = [
            lead,
            lane("w1", "default", false),
            lane("ok", "army", false),
        ];
        let p = plan(
            &lanes,
            &rooms,
            SignIn::PerDirectory,
            false,
            &Policy::default(),
        );
        let moved: Vec<&str> = p
            .iter()
            .filter_map(|a| match a {
                Action::Move { session_id, .. } => Some(session_id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(moved, vec!["w1", "lead"]);
    }

    #[test]
    fn a_shared_sign_in_asks_once_then_continues_each_session() {
        let lanes = [
            lane("a", "default", true),
            lane("b", "default", true),
            lane("c", "default", false),
        ];
        let ask = plan(&lanes, &[], SignIn::Shared, false, &Policy::default());
        assert_eq!(
            ask,
            vec![Action::AskSignIn {
                from: "default".into(),
                waiting: vec!["a".into(), "b".into()]
            }]
        );
        let go = plan(&lanes, &[], SignIn::Shared, true, &Policy::default());
        assert_eq!(
            go,
            vec![
                Action::Continue {
                    session_id: "a".into()
                },
                Action::Continue {
                    session_id: "b".into()
                }
            ]
        );
    }

    #[test]
    fn no_key_sequence_this_module_makes_can_choose_a_paid_option() {
        for at_menu in [true, false] {
            assert!(keys_are_free(&continue_keys(at_menu)));
            assert!(keys_are_free(&exit_keys(at_menu)));
            assert_eq!(
                continue_keys(at_menu).first() == Some(&Key::Escape),
                at_menu
            );
        }
        assert!(keys_are_free(&[Key::Text(resume_line(
            "/h/.claude-acct-army",
            "s1",
            false
        ))]));
        for bad in [
            "3",
            "2",
            "/usage-credits",
            "Switch to usage credits",
            "\u{1b}[B",
            "add funds",
            "/upgrade",
            "/extra-usage",
        ] {
            assert!(!keys_are_free(&[Key::Text(bad.into())]), "{bad} passed");
        }
        // The resume line quotes what it is given.
        assert_eq!(
            resume_line("/h/a b", "x'y", false),
            "export CLAUDE_CONFIG_DIR='/h/a b'; claude --resume 'x'\\''y'"
        );
    }

    fn dialog(name: &str) -> String {
        std::fs::read_to_string(format!(
            "{}/tests/fixtures/dialogs/{name}.txt",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap()
    }

    #[test]
    fn each_dialog_is_recognised_and_answered_with_its_safe_option() {
        let trust = dialog("folder-trust");
        let d = detect_dialog(&trust).unwrap();
        assert_eq!(
            d,
            Dialog::FolderTrust {
                path: "/srv/u/src/app".into(),
                home: false
            }
        );
        // The default is "No, exit": a bare Enter would quit.
        assert_eq!(answer(&d, &trust).unwrap(), [Key::Down, Key::Enter]);
        let narrow = trust.replacen("/srv/u/src/app", "/srv/u/s\n rc/app", 1);
        assert_ne!(narrow, trust);
        assert_eq!(detect_dialog(&narrow), Some(d));
        let home = dialog("folder-trust-home");
        assert!(matches!(
            detect_dialog(&home),
            Some(Dialog::FolderTrust { home: true, .. })
        ));
        // Unnumbered options: Exit Claude Code, Change login, Copy to ...
        let other = dialog("other-account");
        assert_eq!(detect_dialog(&other), Some(Dialog::OtherAccount));
        assert_eq!(
            answer(&Dialog::OtherAccount, &other).unwrap(),
            [Key::Down, Key::Down, Key::Enter]
        );
        // Its default is "Go Back": the answer goes up to "Continue".
        let share = dialog("share-confirm");
        assert_eq!(detect_dialog(&share), Some(Dialog::ShareConfirm));
        assert_eq!(
            answer(&Dialog::ShareConfirm, &share).unwrap(),
            [Key::Up, Key::Enter]
        );
        let bg = dialog("background-work");
        assert_eq!(detect_dialog(&bg), Some(Dialog::BackgroundWork));
        assert_eq!(
            answer(&Dialog::BackgroundWork, &bg).unwrap(),
            [Key::Down, Key::Down, Key::Enter]
        );
        // After the copy the session is at its prompt: no dialog.
        assert_eq!(detect_dialog(&dialog("after-copy-prompt")), None);
        assert_eq!(detect_dialog(&dialog("resume-refused-backgrounded")), None);
        assert_eq!(detect_dialog(MENU), None);
    }

    #[test]
    fn the_input_line_is_read_only_at_the_prompt() {
        let empty = dialog("after-copy-prompt");
        assert_eq!(prompt_text(&empty).as_deref(), Some(""));
        let rule = "─".repeat(40);
        let typed = format!("● Done.\n{rule}\n❯ fix the\n  test\n{rule}\n  ? for shortcuts\n");
        assert_eq!(prompt_text(&typed).as_deref(), Some("fix the test"));
        assert_eq!(prompt_text(&dialog("folder-trust")), None);
        assert_eq!(prompt_text("$ "), None);
    }

    #[test]
    fn a_dim_suggestion_in_the_input_line_is_not_typed_text() {
        let rule = "─".repeat(40);
        let pane = |line: &str| format!("● Done.\n{rule}\n{line}\n{rule}\n  ? for shortcuts\n");
        // As tmux `capture-pane -e` showed Claude Code's suggestion.
        let suggestion = pane("❯\u{1b}[39m \u{1b}[2mrun the tests again\u{1b}[0m");
        assert_eq!(
            prompt_text(&unstyled(&suggestion)).as_deref(),
            Some("run the tests again")
        );
        assert_eq!(typed_text(&suggestion).as_deref(), Some(""));
        // A typed start with the rest suggested: only the start was typed.
        let start = pane("❯ /com\u{1b}[2mpact\u{1b}[22m");
        assert_eq!(typed_text(&start).as_deref(), Some("/com"));
        // Plain or coloured text was typed; 38;5;2 is a colour, not dim.
        let plain = pane("❯ fix the test");
        assert_eq!(typed_text(&plain).as_deref(), Some("fix the test"));
        let coloured = pane("❯ \u{1b}[38;5;2mfix\u{1b}[0m the test");
        assert_eq!(typed_text(&coloured).as_deref(), Some("fix the test"));
        // Over two lines, a dim second line is still a suggestion.
        let wrapped = format!(
            "{rule}\n❯ \u{1b}[2mrun the\u{1b}[0m\n  \u{1b}[2mtests\u{1b}[0m\n{rule}\n  ? for shortcuts\n"
        );
        assert_eq!(typed_text(&wrapped).as_deref(), Some(""));
        let typed = format!("{rule}\n❯ fix the\n  test\n{rule}\n  ? for shortcuts\n");
        assert_eq!(typed_text(&typed).as_deref(), Some("fix the test"));
        assert_eq!(typed_text(&dialog("folder-trust")), None);
    }

    #[test]
    fn dialog_words_in_the_transcript_are_not_a_dialog() {
        let prompt = dialog("after-copy-prompt");
        let quoted = prompt.replacen(
            "❯ Run the shell command",
            "● This session belongs to another account\n  Background work is running\n  ❯ 1. Exit and stop tasks\n    2. Stay\n  enter to confirm\n❯ Run the shell command",
            1,
        );
        assert_ne!(quoted, prompt);
        assert_eq!(detect_dialog(&quoted), None);
        assert_eq!(answer(&Dialog::BackgroundWork, &quoted), None);
    }

    #[test]
    fn a_dialog_naming_anything_paid_is_never_answered() {
        let paid = dialog("other-account").replace("Change login", "Buy extra usage");
        assert_ne!(paid, dialog("other-account"));
        assert_eq!(answer(&Dialog::OtherAccount, &paid), None);
        assert!(!keys_are_free(&[Key::Down]));
    }

    #[test]
    fn the_resume_line_carries_the_sessions_own_flags() {
        let argv: Vec<String> = [
            "claude",
            "--dangerously-skip-permissions",
            "--model",
            "opus",
            "--resume",
            "old-id",
            "fix the tests",
        ]
        .map(String::from)
        .to_vec();
        let flags = resume_flags(&argv).unwrap();
        assert_eq!(flags, ["--dangerously-skip-permissions", "--model", "opus"]);
        assert_eq!(
            resume_line_with("/h/.claude-acct-b", "s1", false, &flags),
            "export CLAUDE_CONFIG_DIR='/h/.claude-acct-b'; claude '--dangerously-skip-permissions' '--model' 'opus' --resume 's1'"
        );
        let node: Vec<String> = [
            "/usr/bin/node",
            "/opt/claude/cli.js",
            "-c",
            "--permission-mode=acceptEdits",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(
            resume_flags(&node).unwrap(),
            ["--permission-mode=acceptEdits"]
        );
    }

    fn argv(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn a_flag_the_keeper_does_not_know_stops_the_move() {
        // A value flag it does not know would take the next word as its
        // value: refuse rather than guess.
        let e = resume_flags(&argv(&[
            "claude",
            "--tools",
            "Bash",
            "--dangerously-skip-permissions",
        ]))
        .unwrap_err();
        assert!(e.contains("--tools"), "{e}");
        assert!(resume_flags(&argv(&["claude", "--debug-file", "/x"])).is_err());
        // Known value flags keep their value; -n before --resume is not
        // left without one.
        assert_eq!(
            resume_flags(&argv(&[
                "claude",
                "--dangerously-skip-permissions",
                "-n",
                "lead"
            ]))
            .unwrap(),
            ["--dangerously-skip-permissions", "-n", "lead"]
        );
        assert!(resume_flags(&argv(&["claude", "-n"])).is_err());
        // Variadic flags keep every value.
        assert_eq!(
            resume_flags(&argv(&["claude", "--add-dir", "/a", "/b", "--verbose"])).unwrap(),
            ["--add-dir", "/a", "/b", "--verbose"]
        );
        // --resume with and without an id, --session-id, --fork-session.
        assert_eq!(
            resume_flags(&argv(&[
                "claude",
                "-r",
                "--session-id",
                "x",
                "--fork-session"
            ]))
            .unwrap(),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_command_line_from_ps_carries_only_flags_without_spaces() {
        // ps output split at spaces: `-n "my lane"` became two words.
        assert!(resume_flags_from_ps(&argv(&["claude", "-n", "my", "lane"])).is_err());
        assert!(resume_flags_from_ps(&argv(&["claude", "--model", "opus"])).is_err());
        assert!(resume_flags_from_ps(&argv(&["claude", "fix", "it"])).is_err());
        assert_eq!(
            resume_flags_from_ps(&argv(&[
                "claude",
                "--dangerously-skip-permissions",
                "--model=opus",
                "-c"
            ]))
            .unwrap(),
            ["--dangerously-skip-permissions", "--model=opus"]
        );
        assert_eq!(
            resume_flags_from_ps(&argv(&["/usr/bin/node", "/opt/claude/cli.js", "--verbose"]))
                .unwrap(),
            ["--verbose"]
        );
    }

    #[test]
    fn the_prompt_is_recognised_only_when_it_shows() {
        assert!(at_prompt(&dialog("after-copy-prompt")));
        for d in [
            "folder-trust",
            "other-account",
            "share-confirm",
            "background-work",
            "resume-refused-backgrounded",
        ] {
            assert!(!at_prompt(&dialog(d)), "{d}");
        }
        // An unknown screen after a resume is not a prompt.
        let login = "Select login method:\n\n ❯ 1. Claude account\n   2. Console account\n\n Enter to confirm · Esc to cancel\n";
        assert!(!at_prompt(login));
        assert!(!at_prompt(MENU));
    }
}
