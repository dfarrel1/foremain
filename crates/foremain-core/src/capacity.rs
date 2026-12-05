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

fn has_room(r: &Room, p: &Policy) -> bool {
    !r.maxed && r.used_percent.is_some_and(|u| u < p.ceiling) && r.sessions < p.lane_cap
}

/// The account with the most room: under the ceiling and the lane cap, not
/// maxed, least used, then fewest sessions. `None` when no account has room
/// (an account whose usage was not read has none). For a new unattended run,
/// such as the daily review (design 15.10).
pub fn most_room<'a>(rooms: &'a [Room], policy: &Policy) -> Option<&'a Room> {
    rooms.iter().filter(|r| has_room(r, policy)).min_by(|a, b| {
        a.used_percent
            .partial_cmp(&b.used_percent)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.sessions.cmp(&b.sessions))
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
                    .min_by(|a, b| {
                        a.used_percent
                            .partial_cmp(&b.used_percent)
                            .unwrap_or(std::cmp::Ordering::Equal)
                            .then(a.sessions.cmp(&b.sessions))
                    });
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
        Key::Text(t) if t == CONTINUE => true,
        Key::Text(t) => {
            let low = t.to_lowercase();
            let digit_or_arrow =
                t.trim().chars().all(|c| c.is_ascii_digit()) || t.contains('\u{1b}');
            !digit_or_arrow && !PAID.iter().any(|p| low.contains(p))
        }
    })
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
    fn most_room_is_the_least_used_account_under_ceiling_and_cap() {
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
}
