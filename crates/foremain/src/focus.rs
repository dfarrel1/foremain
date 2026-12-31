//! Keeping focus lanes going (design 46.8): a lane named with `foremain
//! hunger focus add` that sits idle at its prompt is told to go on, by the
//! keeper of the machine it runs on.

use std::collections::BTreeMap;
use std::path::PathBuf;

use foremain_core::capacity::{self, Key};
use foremain_core::fleet::Lease;
use foremain_core::session_view::{Row, View};
use serde::{Deserialize, Serialize};

use crate::sessions::ctx::Ctx;
use crate::sessions::limits::{self, Panes};

/// How long a focus lane sits idle before the keeper steps in: the limit of
/// a lane whose turn ended (design 54.2).
pub const IDLE_SECS: i64 = 180;
/// How long the same typed text stays unsent before the keeper asks.
pub const TYPED_SECS: i64 = 600;
/// Seconds before the same lane is prompted again.
pub const AGAIN_SECS: i64 = 1080;

/// Prompts in a row that leave the lane's checkout as it was before the
/// keeper stops prompting it and asks (F46).
pub const FRUITLESS: u32 = 3;

/// What the keeper remembers of one focus lane between passes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Memo {
    /// When it was last prompted, or last asked about as stalled (Unix
    /// seconds); 0 when never.
    pub prompted: i64,
    /// The text seen waiting in its input line, and since when.
    #[serde(default)]
    pub typed: String,
    /// When that text was first seen.
    #[serde(default)]
    pub since: i64,
    /// The text an ask was raised for, while it stays in the line.
    #[serde(default)]
    pub asked: String,
    /// The lane's progress when it was last prompted: its checkout and the
    /// tool calls in its transcript.
    #[serde(default)]
    pub mark: String,
    /// Prompts since that progress last changed.
    #[serde(default)]
    pub fruitless: u32,
    /// Whether the ask for a lane that did nothing after [`FRUITLESS`]
    /// prompts was raised for this state of its checkout.
    #[serde(default)]
    pub stalled: bool,
}

/// What to do with an idle focus lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Nothing yet.
    Wait,
    /// Send the focus prompt.
    Prompt,
    /// Raise one ask showing the text left unsent in its input line; the
    /// keeper neither sends it nor types on top of it.
    AskTyped,
    /// Raise one ask: [`FRUITLESS`] prompts made no progress.
    AskStalled,
}

/// The step for an idle focus lane whose input line holds `typed`. `mark`
/// gives its progress (checkout and tool calls); it is read only when the
/// lane is due a prompt.
pub fn step(m: &mut Memo, typed: &str, now: i64, mark: &dyn Fn() -> String) -> Step {
    if m.typed != typed {
        typed.clone_into(&mut m.typed);
        m.since = now;
    }
    if !typed.is_empty() {
        if m.asked == typed || now - m.since < TYPED_SECS {
            return Step::Wait;
        }
        typed.clone_into(&mut m.asked);
        return Step::AskTyped;
    }
    if now - m.prompted < AGAIN_SECS {
        return Step::Wait;
    }
    m.asked.clear();
    let mark = mark();
    if mark != m.mark {
        m.mark = mark;
        m.fruitless = 0;
        m.stalled = false;
    }
    m.prompted = now;
    if m.fruitless < FRUITLESS {
        m.fruitless += 1;
        Step::Prompt
    } else if m.stalled {
        Step::Wait
    } else {
        m.stalled = true;
        Step::AskStalled
    }
}

/// A lane's progress: the state of the checkout at `cwd` (its commit,
/// changed files and diff size; empty outside a checkout) and the number of
/// tool calls in the session's transcript, so a lane that works elsewhere,
/// reviewing or in another folder, counts as moving.
fn progress_mark(ctx: &Ctx, session_id: &str, cwd: &str) -> String {
    let tools = crate::sessions::collect::claude_transcripts(ctx)
        .get(session_id)
        .and_then(|p| std::fs::read(p).ok())
        .map_or(0, |b| tool_calls(&b));
    format!("{}\ntools {tools}", checkout_mark(cwd))
}

/// The tool calls in a Claude Code transcript.
fn tool_calls(transcript: &[u8]) -> usize {
    let needle = br#""type":"tool_use""#;
    transcript
        .windows(needle.len())
        .filter(|w| w == needle)
        .count()
}

/// The state of the checkout at `cwd`: its commit, changed files and diff
/// size; empty outside a checkout.
fn checkout_mark(cwd: &str) -> String {
    let dir = std::path::Path::new(cwd);
    [
        &["rev-parse", "HEAD"][..],
        &["status", "--porcelain"],
        &["diff", "HEAD", "--shortstat"],
    ]
    .iter()
    .map(|args| crate::repo::git_out(dir, args).unwrap_or_default())
    .collect::<Vec<_>>()
    .join("\n")
}

/// Raise the one ask for a focus lane; a newer one replaces it.
fn raise_ask(ctx: &Ctx, lane: &str, title: String, why: String) -> Result<String, String> {
    let r = foremain_core::ask::Raise {
        harness: "foremain".into(),
        session_id: format!("focus-{lane}"),
        session: "focus lanes".into(),
        machine: ctx.machine.clone(),
        repo: None,
        title,
        why,
        options: vec!["given it work".into(), "take it off focus".into()],
        if_silent: "The keeper leaves the lane as it is and does not prompt it.".into(),
        attribution: foremain_core::team::Attribution::default(),
        route: "self".into(),
    };
    crate::sessions::asks::raise(&ctx.asks(), &r, ctx.now * 1000).map(|a| a.id)
}

/// The keys to send for `step`, with the line for the keeper's log; for an
/// ask, no keys, and the ask raised.
fn act(
    ctx: &Ctx,
    lane: &str,
    step: Step,
    typed: &str,
    prompt: &str,
) -> Result<Option<(Vec<Key>, String)>, String> {
    let (title, why, did) = match step {
        Step::Wait => return Ok(None),
        Step::Prompt => {
            return Ok(Some((
                vec![Key::Text(prompt.to_owned()), Key::Enter],
                "idle at its prompt, told to keep going".into(),
            )));
        }
        Step::AskTyped => (
            format!("Focus lane {lane} has text waiting in its input line"),
            format!(
                "The lane has sat idle for 10 minutes with this text unsent in its \
                 input line. The keeper neither sends it nor types on top of it:\n\n{typed}"
            ),
            "text waiting at its prompt",
        ),
        Step::AskStalled => (
            format!("Focus lane {lane} did nothing after {FRUITLESS} prompts"),
            format!(
                "The keeper prompted it {FRUITLESS} times; its checkout did not change \
                 and it called no tool (F46). It is not prompted again until one of \
                 them changes."
            ),
            "no progress after three prompts",
        ),
    };
    let id = raise_ask(ctx, lane, title, why)?;
    Ok(Some((Vec::new(), format!("{did}, raised ask {id}"))))
}

/// The session that carries `lane` here, when every session carrying it has
/// been idle for [`IDLE_SECS`]: the one that spoke last.
fn idle_session<'a>(lane: &str, leases: &[Lease], rows: &'a [Row], now: i64) -> Option<&'a Row> {
    let lease = leases.iter().find(|l| l.lane == lane);
    let carrying: Vec<&Row> = rows
        .iter()
        .filter(|r| {
            r.tab.as_deref() == Some(lane)
                || r.label == lane
                || lease.is_some_and(|l| {
                    crate::fleet_cmd::lane_has_session(l, std::slice::from_ref(*r))
                })
        })
        .collect();
    carrying
        .iter()
        .all(|r| r.state == View::Idle && now - r.active.max(r.spoke) >= IDLE_SECS)
        .then(|| carrying.into_iter().max_by_key(|r| r.spoke))
        .flatten()
}

fn memo_path(ctx: &Ctx) -> PathBuf {
    ctx.keeper_dir().join("focus.json")
}

/// One pass over the focus lanes running on this machine (design 46.8).
/// A lane that is working, at a question, at a dialog or at a usage limit is
/// left alone, as is one whose window the keeper cannot read. Returns lines
/// for the keeper's log.
pub fn keep_going(
    ctx: &Ctx,
    focus: &[String],
    leases: &[Lease],
    rows: &[Row],
    terminals: &[Box<dyn Panes>],
    tty_of: &dyn Fn(i64) -> Option<String>,
    prompt: &str,
) -> Result<Vec<String>, String> {
    let path = memo_path(ctx);
    let mut memo: BTreeMap<String, Memo> = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let before = memo.clone();
    memo.retain(|lane, _| focus.contains(lane));
    let mut log = Vec::new();
    for lane in focus {
        let Some(row) = idle_session(lane, leases, rows, ctx.now) else {
            continue;
        };
        let Some(tty) = row.pid.and_then(tty_of) else {
            continue;
        };
        let Some((t, id)) = terminals.iter().find_map(|t| {
            let pane = t.list().into_iter().find(|p| p.tty == tty)?;
            Some((t, pane.id))
        }) else {
            continue;
        };
        let styled = t.styled(&id);
        let text = styled
            .as_deref()
            .map_or_else(|| t.text(&id), capacity::unstyled);
        if capacity::detect_dialog(&text).is_some() || capacity::detect(&text).is_some() {
            continue;
        }
        let Some(typed) = styled
            .as_deref()
            .map_or_else(|| capacity::prompt_text(&text), capacity::typed_text)
        else {
            continue;
        };
        let m = memo.entry(lane.clone()).or_default();
        let next = step(m, &typed, ctx.now, &|| {
            progress_mark(ctx, &row.session_id, &row.cwd)
        });
        let line = match act(ctx, lane, next, &typed, prompt) {
            Ok(None) => continue,
            Ok(Some((keys, did))) if keys.is_empty() => format!("focus lane {lane}: {did}"),
            Ok(Some((keys, did))) => match limits::send_checked(t.as_ref(), &id, &keys) {
                Ok(()) => format!("focus lane {lane}: {did}"),
                Err(e) => format!("focus lane {lane}: {e}"),
            },
            Err(e) => format!("focus lane {lane}: raise the ask: {e}"),
        };
        log.push(line);
    }
    if memo != before {
        let text = serde_json::to_vec(&memo).map_err(|e| e.to_string())?;
        crate::hook::state::write_private(&path, &text)
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(log)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    const NOW: i64 = 1_000_000;
    const RULE: &str = "────────────────────────────────────────";

    fn row(label: &str, state: View, idle_for: i64, pid: i64) -> Row {
        let mut r: Row = serde_json::from_value(serde_json::json!({
            "machine": "host-a", "harness": "claude-code", "session_id": label,
            "label": label, "state": "idle", "named": true, "cwd": "/nowhere",
            "active": NOW - idle_for, "spoke": NOW - idle_for, "pid": pid,
        }))
        .unwrap();
        r.state = state;
        r
    }

    fn same() -> String {
        "abc".into()
    }

    #[test]
    fn an_idle_focus_lane_has_the_limit_of_every_lane_whose_turn_ended() {
        let turn = foremain_workgraph::waits::Kind::Turn;
        assert_eq!(turn.limit(), Some(IDLE_SECS));
    }

    #[test]
    fn an_empty_prompt_is_prompted_once_each_spacing() {
        let mut m = Memo::default();
        assert_eq!(step(&mut m, "", NOW, &same), Step::Prompt);
        assert_eq!(step(&mut m, "", NOW + AGAIN_SECS - 1, &same), Step::Wait);
        assert_eq!(step(&mut m, "", NOW + AGAIN_SECS, &same), Step::Prompt);
    }

    #[test]
    fn typed_text_is_never_typed_on_top_of() {
        let mut m = Memo::default();
        assert_eq!(step(&mut m, "fix the", NOW, &same), Step::Wait);
        // Still being written: the wait starts again.
        assert_eq!(step(&mut m, "fix the test", NOW + 500, &same), Step::Wait);
        assert_eq!(step(&mut m, "fix the test", NOW + 1000, &same), Step::Wait);
        // Left for 10 minutes: one ask, never Enter, never the prompt on top.
        let later = NOW + 500 + TYPED_SECS;
        assert_eq!(step(&mut m, "fix the test", later, &same), Step::AskTyped);
        for t in [later + 1, later + 5 * AGAIN_SECS] {
            assert_eq!(step(&mut m, "fix the test", t, &same), Step::Wait);
        }
        // Once the line is empty the lane is prompted again.
        let again = later + 6 * AGAIN_SECS;
        assert_eq!(step(&mut m, "", again, &same), Step::Prompt);
    }

    #[test]
    fn tool_calls_are_counted_in_a_transcript() {
        let t = br#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"a"},{"type":"text"}]}}
{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"a"}]}}
{"type":"assistant","message":{"content":[{"type":"tool_use","id":"b"}]}}"#;
        assert_eq!(tool_calls(t), 2);
        assert_eq!(tool_calls(b""), 0);
    }

    #[test]
    fn three_prompts_that_change_nothing_raise_one_ask() {
        let mut m = Memo::default();
        let mut t = NOW;
        for _ in 0..FRUITLESS {
            assert_eq!(step(&mut m, "", t, &same), Step::Prompt);
            t += AGAIN_SECS;
        }
        assert_eq!(step(&mut m, "", t, &same), Step::AskStalled);
        // Asked once; the checkout is read at most once each spacing.
        assert_eq!(step(&mut m, "", t + 1, &|| unreachable!()), Step::Wait);
        assert_eq!(step(&mut m, "", t + AGAIN_SECS, &same), Step::Wait);
        // Work in the checkout starts the count again.
        let moved = || "abd".to_owned();
        t += 2 * AGAIN_SECS;
        assert_eq!(step(&mut m, "", t, &moved), Step::Prompt);
        assert_eq!(m.fruitless, 1);
        assert!(!m.stalled);
    }

    #[test]
    fn a_lane_counts_as_idle_only_when_every_session_of_it_is() {
        let rows = [
            row("idle", View::Idle, 700, 1),
            row("young", View::Idle, IDLE_SECS - 1, 2),
            row("two", View::Idle, 700, 3),
            row("two", View::Busy, 0, 4),
            row("asks", View::Ask, 700, 5),
            row("limit", View::Limit, 700, 6),
        ];
        let of = |lane| idle_session(lane, &[], &rows, NOW).and_then(|r| r.pid);
        assert_eq!(of("idle"), Some(1));
        for lane in ["young", "two", "asks", "limit", "elsewhere"] {
            assert_eq!(of(lane), None, "{lane}");
        }
    }

    /// Panes by id, with the keys sent to each.
    struct Fake {
        panes: Vec<(&'static str, String)>,
        sent: Rc<RefCell<Vec<(String, Key)>>>,
    }
    impl Panes for Fake {
        fn list(&self) -> Vec<limits::Pane> {
            self.panes
                .iter()
                .map(|(id, _)| limits::Pane {
                    id: (*id).into(),
                    tty: format!("/dev/{id}"),
                })
                .collect()
        }
        fn text(&self, id: &str) -> String {
            self.panes
                .iter()
                .find(|(p, _)| *p == id)
                .map_or_default(|(_, t)| t.clone())
        }
        fn styled(&self, id: &str) -> Option<String> {
            Some(self.text(id)).filter(|t| t.contains('\u{1b}'))
        }
        fn foreground(&self, _: &str) -> Option<String> {
            None
        }
        fn send(&self, id: &str, key: &Key) -> Result<(), String> {
            self.sent.borrow_mut().push((id.into(), key.clone()));
            Ok(())
        }
    }

    fn ctx_at(home: &std::path::Path, now: i64) -> Ctx {
        Ctx {
            home: home.to_path_buf(),
            state: home.join("state"),
            env: foremain_bus::Env::from_pairs(std::iter::empty::<(&str, &str)>()),
            now,
            machine: "host-a".into(),
            config: crate::sessions::ctx::SessionsConfig::default(),
            probe: Box::new(crate::sessions::ctx::System),
            user_config: std::sync::OnceLock::new(),
        }
    }

    #[test]
    fn only_a_named_idle_lane_at_its_prompt_is_told_to_go_on() {
        let t = tempfile::tempdir().unwrap();
        let ctx = ctx_at(t.path(), NOW);
        let at_prompt = format!("● Done.\n{RULE}\n❯ \n{RULE}\n  ? for shortcuts\n");
        let dialog = format!(
            "{RULE}\n Background work is running\n\n ❯ Stay\n\n enter to confirm · esc to cancel\n"
        );
        // Claude Code's dim suggestion in an empty line, as tmux shows it.
        let suggestion = format!(
            "● Done.\n{RULE}\n❯ \u{1b}[2mcommit this\u{1b}[0m\n{RULE}\n  ? for shortcuts\n"
        );
        let sent = Rc::new(RefCell::new(Vec::new()));
        let panes: Vec<Box<dyn Panes>> = vec![Box::new(Fake {
            panes: vec![
                ("p1", at_prompt.clone()),
                ("p2", dialog),
                ("p3", at_prompt),
                ("p4", suggestion),
            ],
            sent: sent.clone(),
        })];
        let rows = [
            row("a", View::Idle, 700, 1),
            row("b", View::Idle, 700, 2),
            // Idle at its prompt and not a focus lane.
            row("c", View::Idle, 700, 3),
            row("d", View::Idle, 700, 4),
        ];
        let focus = ["a", "b", "d", "elsewhere"].map(String::from);
        let pass = || {
            keep_going(
                &ctx,
                &focus,
                &[],
                &rows,
                &panes,
                &|pid| Some(format!("/dev/p{pid}")),
                "go on",
            )
            .unwrap()
        };
        let log = pass();
        assert_eq!(log.len(), 2, "{log:?}");
        assert!(log[0].contains("focus lane a"), "{log:?}");
        assert!(log[1].contains("focus lane d"), "{log:?}");
        let go = |p: &str| {
            [
                (p.to_owned(), Key::Text("go on".into())),
                (p.to_owned(), Key::Enter),
            ]
        };
        assert_eq!(*sent.borrow(), [go("p1"), go("p4")].concat());
        // The next pass remembers it.
        assert_eq!(pass(), Vec::<String>::new());
        assert_eq!(sent.borrow().len(), 4);
    }

    #[test]
    fn a_lane_that_does_nothing_after_three_prompts_gets_one_ask() {
        let t = tempfile::tempdir().unwrap();
        let at_prompt = format!("● Done.\n{RULE}\n❯ \n{RULE}\n  ? for shortcuts\n");
        let sent = Rc::new(RefCell::new(Vec::new()));
        let panes: Vec<Box<dyn Panes>> = vec![Box::new(Fake {
            panes: vec![("p1", at_prompt)],
            sent: sent.clone(),
        })];
        let focus = ["a".to_owned()];
        let mut logs = Vec::new();
        for k in 0..6 {
            let now = NOW + k * AGAIN_SECS;
            let rows = [row("a", View::Idle, 700, 1)].map(|mut r| {
                r.active = now - 700;
                r.spoke = now - 700;
                r
            });
            let ctx = ctx_at(t.path(), now);
            let tty = |pid| Some(format!("/dev/p{pid}"));
            logs.extend(keep_going(&ctx, &focus, &[], &rows, &panes, &tty, "go on").unwrap());
        }
        assert_eq!(sent.borrow().len(), 2 * FRUITLESS as usize, "{logs:?}");
        assert_eq!(logs.len(), FRUITLESS as usize + 1, "{logs:?}");
        assert!(logs[3].contains("raised ask"), "{logs:?}");
        let asks = std::fs::read_dir(ctx_at(t.path(), NOW).asks())
            .unwrap()
            .count();
        assert_eq!(asks, 1);
    }
}
