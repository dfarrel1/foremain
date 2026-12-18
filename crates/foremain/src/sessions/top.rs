//! `foremain top`: the live view of every session on every computer
//! (design 27), a `ratatui` front end over the layout
//! `foremain_core::session_view` decides.
//!
//! One screen, most important first: a header with the counts per group and
//! each computer's freshness, the summary digest, then the sessions grouped
//! as needs you, working, stuck or stopped, waiting, one aligned line each,
//! then one table of accounts and one line of bus health.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foremain_core::session_view::{
    self, Columns, DetailKind, Group, JobKind, Line as VLine, Overview, Progress, QUIET_NOTE, Row,
    View, ViewOpts,
};
use ratatui::Frame;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use foremain_core::peripheral_resources::{Level, Resources};

use super::accounts::{self, Cache};
use super::ctx::{Ctx, SessionsConfig};
use super::limits;

/// The palette, one colour per computer in display order.
pub const PALETTE: [Color; 5] = [
    Color::Cyan,
    Color::Magenta,
    Color::Blue,
    Color::Green,
    Color::Yellow,
];

fn group_color(g: Group) -> Color {
    match g {
        Group::NeedsYou => Color::Magenta,
        Group::Working => Color::Green,
        Group::Stalled => Color::Yellow,
        Group::Stopped => Color::Red,
        Group::Waiting => Color::Gray,
        Group::Done => Color::DarkGray,
    }
}

/// Everything one frame shows.
#[derive(Debug, Clone, Default)]
pub struct TopState {
    /// Every session, every computer.
    pub rows: Vec<Row>,
    /// This computer.
    pub me: String,
    /// Toggles.
    pub opts: ViewOpts,
    /// Hide the accounts table.
    pub hide_accounts: bool,
    /// Selected session index.
    pub sel: usize,
    /// Freshness text per computer.
    pub fresh: BTreeMap<String, String>,
    /// Work-map progress by `machine/session_id`.
    pub progress: BTreeMap<String, Progress>,
    /// The summary digest.
    pub overview: Overview,
    /// Now, Unix seconds.
    pub now: i64,
    /// Other computers configured (shown even before they answer).
    pub hosts: Vec<String>,
    /// Activity per minute, by `machine/session_id`: one cell per minute,
    /// oldest first, `Some(true)` working.
    pub history: BTreeMap<String, Vec<Option<bool>>>,
    /// Account caches, every computer.
    pub accounts: Vec<Cache>,
    /// Bus health lines: (computer, line).
    pub buses: Vec<(String, String)>,
    /// CPU, memory and disk per computer, with disk forecasts (30.8).
    pub resources: BTreeMap<String, Resources>,
    /// A one-line message for the footer (the result of the last key).
    pub flash: String,
    /// When the texts a failed job is named in were read, and the texts:
    /// bus messages and ledger entries, each with when it was written
    /// (27.2).
    pub named: (i64, Vec<(i64, String)>),
    /// Rows that matter per computer in the last peripheral fleet check.
    pub drift: BTreeMap<String, usize>,
}

impl TopState {
    fn machines(&self) -> Vec<String> {
        session_view::machine_order(
            self.rows
                .iter()
                .map(|r| r.machine.clone())
                .chain(self.hosts.iter().cloned())
                .chain(self.accounts.iter().map(|c| c.machine.clone())),
            &self.me,
        )
    }

    fn colors(&self) -> BTreeMap<String, Color> {
        self.machines()
            .into_iter()
            .enumerate()
            .map(|(i, m)| (m, PALETTE[i % PALETTE.len()]))
            .collect()
    }

    /// Lines of the session list.
    pub fn lines(&self, width: usize) -> Vec<VLine> {
        let mut v = if self.opts.show_summary {
            session_view::digest_lines_with(
                &self.overview,
                self.now,
                &session_view::repeat_failures(&self.rows),
            )
        } else {
            Vec::new()
        };
        v.extend(session_view::layout(
            &self.rows,
            &self.opts,
            self.now,
            &self.progress,
            width,
        ));
        v
    }

    /// The selectable sessions in display order.
    pub fn sessions(&self, width: usize) -> Vec<usize> {
        self.lines(width)
            .iter()
            .filter_map(|l| match l {
                VLine::Session { row, .. } => Some(*row),
                _ => None,
            })
            .collect()
    }

    /// Record one sample of every session's state for the activity strip.
    pub fn sample(&mut self, minute_changed: bool) {
        for r in &self.rows {
            let h = self
                .history
                .entry(format!("{}/{}", r.machine, r.session_id))
                .or_insert_with(|| vec![None; session_view::SPARK_W]);
            if minute_changed {
                h.remove(0);
                h.push(None);
            }
            let last = h.last_mut().expect("ten cells");
            *last = Some(r.state == View::Busy || last.unwrap_or(false));
        }
    }
}

/// What a key asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Keep going.
    None,
    /// Leave.
    Quit,
    /// Bring this session's tab to the front: its tab name, or its process.
    Focus {
        /// The recorded tab name.
        tab: Option<String>,
        /// The session's process.
        pid: Option<i64>,
    },
}

/// Apply one key.
pub fn key(st: &mut TopState, code: KeyCode, width: usize) -> Action {
    let sessions = st.sessions(width);
    let n = sessions.len();
    let current = sessions
        .get(st.sel.min(n.saturating_sub(1)))
        .map(|i| st.rows[*i].clone());
    let k = |r: &Row| format!("{}/{}", r.machine, r.session_id);
    st.flash.clear();
    match code {
        KeyCode::Char('q') | KeyCode::Esc => return Action::Quit,
        KeyCode::Down | KeyCode::Char('j') => st.sel = (st.sel + 1).min(n.saturating_sub(1)),
        KeyCode::Up | KeyCode::Char('k') => st.sel = st.sel.saturating_sub(1),
        KeyCode::Char(' ') | KeyCode::Right | KeyCode::Enter => {
            if let Some(r) = &current {
                let key = k(r);
                if !st.opts.opened.remove(&key) {
                    st.opts.opened.insert(key);
                }
            }
        }
        KeyCode::Left => {
            if let Some(r) = &current {
                st.opts.opened.remove(&k(r));
            }
        }
        KeyCode::Char('a') => st.opts.show_all = !st.opts.show_all,
        KeyCode::Char('v') => st.opts.show_summary = !st.opts.show_summary,
        KeyCode::Char('u') => st.hide_accounts = !st.hide_accounts,
        KeyCode::Char('m') => {
            let mut opts: Vec<Option<String>> = vec![None];
            opts.extend(
                session_view::machine_order(st.rows.iter().map(|r| r.machine.clone()), &st.me)
                    .into_iter()
                    .filter(|m| st.rows.iter().any(|r| &r.machine == m))
                    .map(Some),
            );
            let i = opts.iter().position(|o| *o == st.opts.only).unwrap_or(0);
            st.opts.only = opts[(i + 1) % opts.len()].clone();
            st.sel = 0;
        }
        KeyCode::Char('o') => match current {
            Some(r) if r.machine == st.me => {
                return Action::Focus {
                    tab: r.tab.clone(),
                    pid: r.pid,
                };
            }
            Some(r) => {
                st.flash = format!(
                    "{} runs on {}: o brings forward tabs on this computer only",
                    r.label, r.machine
                );
            }
            None => {}
        },
        _ => {}
    }
    Action::None
}

fn pad(s: &str, w: usize) -> String {
    let c = session_view::clip(s, w);
    format!("{c}{}", " ".repeat(w.saturating_sub(c.chars().count())))
}

fn rpad(s: &str, w: usize) -> String {
    let c = session_view::clip(s, w);
    format!("{}{c}", " ".repeat(w.saturating_sub(c.chars().count())))
}

/// One line per bus and peer, the columns aligned across every computer's
/// rows: bus, peer, then each direction coloured by its state (green
/// delivering, amber slow, red not arriving, grey not joined or unknown).
fn bus_rows(st: &TopState) -> Vec<Line<'static>> {
    use crate::bus_status::{Level, parse_line};
    let rows: Vec<(String, crate::bus_status::Row)> = st
        .buses
        .iter()
        .map(|(m, b)| {
            let who = if *m == st.me {
                String::new()
            } else {
                format!("{m}: ")
            };
            (who, parse_line(b))
        })
        .collect();
    let who_w = rows
        .iter()
        .map(|(w, _)| w.chars().count())
        .max()
        .unwrap_or(0);
    let mut widths = [0usize; 4];
    for (_, r) in &rows {
        if r.len() > 1 {
            for (i, (t, _)) in r.iter().take(4).enumerate() {
                widths[i] = widths[i].max(t.chars().count());
            }
        }
    }
    rows.into_iter()
        .map(|(who, r)| {
            let mut spans = vec![Span::styled(format!("   {who:<who_w$}"), dim())];
            let n = r.len();
            for (i, (t, level)) in r.into_iter().enumerate() {
                let style = match level {
                    Level::Label => Style::new(),
                    Level::Good => Style::new().fg(Color::Green),
                    Level::Slow => Style::new().fg(Color::Yellow),
                    Level::Bad => Style::new().fg(Color::Red).add_modifier(Modifier::BOLD),
                    Level::Idle => Style::new().fg(Color::DarkGray),
                };
                let text = if i < 4 && i + 1 < n && n > 1 {
                    format!("{t:<w$}  ", w = widths[i])
                } else {
                    format!("{t}  ")
                };
                spans.push(Span::styled(text, style));
            }
            Line::from(spans)
        })
        .collect()
}

fn dim() -> Style {
    Style::new().add_modifier(Modifier::DIM)
}

/// One session's line.
fn session_line(
    st: &TopState,
    r: &Row,
    what: &str,
    progress: &str,
    c: &Columns,
    colors: &BTreeMap<String, Color>,
    selected: bool,
) -> Line<'static> {
    let g = session_view::group_of(r);
    let mark = if r.state == View::Idle {
        g.mark()
    } else {
        r.state.mark()
    };
    let mut spans = vec![
        Span::raw("  "),
        Span::styled(
            format!("{mark} "),
            Style::new().fg(group_color(g)).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            pad(&r.machine, c.machine),
            Style::new().fg(colors.get(&r.machine).copied().unwrap_or(Color::Cyan)),
        ),
        Span::raw("  "),
    ];
    if c.project > 0 {
        spans.push(Span::styled(
            pad(&session_view::project(&r.cwd, r.repo.as_deref()), c.project),
            Style::new().fg(Color::Cyan),
        ));
        spans.push(Span::raw("  "));
    }
    spans.push(Span::styled(
        pad(&r.label, c.name),
        Style::new().add_modifier(Modifier::BOLD),
    ));
    spans.push(Span::raw("  "));
    if c.account > 0 {
        spans.push(Span::styled(
            pad(r.account.as_deref().unwrap_or(""), c.account),
            dim(),
        ));
        spans.push(Span::raw("  "));
    }
    let what = if progress.is_empty() {
        what.to_owned()
    } else {
        format!("{progress}  {what}")
    };
    let what_style = match g {
        Group::NeedsYou => Style::new().fg(Color::Magenta),
        Group::Stalled => Style::new().fg(Color::Yellow),
        Group::Stopped => Style::new().fg(Color::Red),
        Group::Waiting | Group::Done => dim(),
        Group::Working => Style::new(),
    };
    spans.push(Span::styled(pad(&what, c.what), what_style));
    spans.push(Span::raw("  "));
    let spoke = if r.spoke > 0 { r.spoke } else { r.active };
    spans.push(Span::styled(
        rpad(&session_view::ago(st.now, spoke), session_view::AGE_W),
        dim(),
    ));
    if c.spark {
        let spark: String = st
            .history
            .get(&format!("{}/{}", r.machine, r.session_id))
            .map_or_else(
                || " ".repeat(session_view::SPARK_W),
                |h| {
                    h.iter()
                        .map(|c| match c {
                            None => ' ',
                            Some(true) => '█',
                            Some(false) => '▁',
                        })
                        .collect()
                },
            );
        spans.push(Span::raw("  "));
        spans.push(Span::styled(spark, Style::new().fg(Color::Green)));
    }
    if selected {
        for s in &mut spans {
            s.style = s.style.add_modifier(Modifier::REVERSED);
        }
    }
    Line::from(spans)
}

/// One job's line: its mark, computer, name, what it is doing or why it
/// failed, and its age.
fn job_line(
    st: &TopState,
    r: &Row,
    c: &Columns,
    colors: &BTreeMap<String, Color>,
) -> Line<'static> {
    let (mark, color) = match session_view::job_kind(r) {
        JobKind::Running => ("●", Color::Green),
        JobKind::Queued => ("○", Color::Gray),
        JobKind::Held => ("◇", Color::Yellow),
        JobKind::Failed => ("✗", Color::Red),
        JobKind::Finished => ("✓", Color::DarkGray),
    };
    let style = if mark == "✗" {
        Style::new().fg(Color::Red)
    } else {
        dim()
    };
    // The same columns as a session line, the project left blank and the
    // account's width given to what it is doing.
    let mut spans = vec![
        Span::raw("  "),
        Span::styled(
            format!("{mark} "),
            Style::new().fg(color).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            pad(&r.machine, c.machine),
            Style::new().fg(colors.get(&r.machine).copied().unwrap_or(Color::Cyan)),
        ),
        Span::raw("  "),
    ];
    if c.project > 0 {
        spans.push(Span::raw(pad("", c.project + 2)));
    }
    let what_w = c.what + if c.account > 0 { c.account + 2 } else { 0 };
    spans.extend([
        Span::styled(
            pad(&r.label, c.name),
            Style::new().add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(pad(&session_view::one_line(&r.last_said), what_w), style),
        Span::raw("  "),
        Span::styled(
            rpad(&session_view::ago(st.now, r.active), session_view::AGE_W),
            dim(),
        ),
    ]);
    Line::from(spans)
}

/// Accounts on one computer at [`limits::EARLY_ASK_PCT`] or more, with
/// sessions, and no other account on that computer under the ceiling and
/// the lane cap (`limits::early_asks` with per-directory sign-ins). `count`
/// gives the sessions on an account. The keeper's early ask (design 31.9)
/// can name more: it knows its computer's sign-in kind (a shared sign-in
/// has nowhere to move at all) and which accounts share `projects/`.
fn nowhere_to_move(c: &Cache, count: impl Fn(&str) -> usize) -> std::collections::BTreeSet<String> {
    let rooms = limits::rooms_counted(c, count);
    limits::early_asks(
        &rooms,
        foremain_core::capacity::SignIn::PerDirectory,
        &foremain_core::capacity::Policy::default(),
        |_| None,
    )
    .into_iter()
    .map(|(name, _, _)| name)
    .collect()
}

/// A session's name in the accounts table: its label, else the start of
/// its id.
fn row_name(r: &Row) -> String {
    if r.label.is_empty() {
        r.session_id.chars().take(8).collect()
    } else {
        r.label.clone()
    }
}

/// `text` cut to `w` characters, the last one `…` when cut.
fn fit(text: &str, w: usize) -> String {
    if text.chars().count() <= w {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(w.saturating_sub(1)).collect();
    if w > 0 {
        out.push('…');
    }
    out
}

/// The accounts table: one line per account, every computer, sessions
/// counted from the rows on screen; a used-up limit in red with its reset.
#[allow(clippy::too_many_lines)]
fn account_lines(st: &TopState, colors: &BTreeMap<String, Color>, w: usize) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    let mut caches: Vec<&Cache> = st.accounts.iter().collect();
    let order = st.machines();
    caches.sort_by_key(|c| order.iter().position(|m| *m == c.machine).unwrap_or(99));
    let ages: Vec<String> = caches
        .iter()
        .map(|c| {
            format!(
                "{} {} ago",
                c.machine,
                session_view::ago(st.now, c.collected_at)
            )
        })
        .collect();
    out.push(Line::from(vec![
        Span::styled(" ACCOUNTS", Style::new().add_modifier(Modifier::BOLD)),
        Span::styled(format!("   read {}   u hides", ages.join(" · ")), dim()),
    ]));
    let mw = caches
        .iter()
        .map(|c| c.machine.chars().count())
        .max()
        .unwrap_or(4)
        .min(12);
    let nw = caches
        .iter()
        .flat_map(|c| c.accounts.iter().map(|a| a.name.chars().count()))
        .max()
        .unwrap_or(4)
        .clamp(4, 14);
    let usage_of = |a: &accounts::Account| -> String {
        if let Some(m) = accounts::maxed_reason(a) {
            format!("⏸ {m}")
        } else if a.limits.is_empty() {
            a.usage_error.as_ref().map_or_else(
                || "usage not read".to_owned(),
                |e| format!("usage unreadable: {e}"),
            )
        } else {
            a.limits
                .iter()
                .map(|l| accounts::limit_text(l, false))
                .collect::<Vec<_>>()
                .join(" · ")
        }
    };
    let usage_w = caches
        .iter()
        .flat_map(|c| c.accounts.iter().map(|a| usage_of(a).chars().count()))
        .max()
        .unwrap_or(10);
    for c in caches {
        let rows_on = |name: &str| -> Vec<&Row> {
            st.rows
                .iter()
                .filter(|r| r.machine == c.machine && r.account.as_deref() == Some(name))
                .collect()
        };
        let nowhere = nowhere_to_move(c, |name| rows_on(name).len());
        if c.accounts.is_empty() {
            out.push(Line::from(vec![
                Span::raw("    "),
                Span::styled(
                    pad(&c.machine, mw),
                    Style::new().fg(colors.get(&c.machine).copied().unwrap_or(Color::Cyan)),
                ),
                Span::styled("  no accounts", dim()),
            ]));
            continue;
        }
        for a in &c.accounts {
            let on = rows_on(&a.name);
            let n = on.len();
            let maxed = accounts::maxed_reason(a);
            let usage = usage_of(a);
            let names: Vec<String> = on.iter().map(|r| row_name(r)).collect();
            let sessions = match n {
                0 => "no sessions".to_owned(),
                1 => format!("1 session: {}", names.join(", ")),
                n => format!("{n} sessions: {}", names.join(", ")),
            };
            let uw = usage_w
                .min(w.saturating_sub(4 + mw + 2 + nw + 2 + 2 + 12))
                .max(10);
            let style = if maxed.is_some() {
                Style::new().fg(Color::Red).add_modifier(Modifier::BOLD)
            } else if n == 0 {
                dim()
            } else {
                Style::new()
            };
            out.push(Line::from(vec![
                Span::raw("    "),
                Span::styled(
                    pad(&c.machine, mw),
                    Style::new().fg(colors.get(&c.machine).copied().unwrap_or(Color::Cyan)),
                ),
                Span::raw("  "),
                Span::styled(
                    pad(
                        if a.name.is_empty() {
                            &a.harness
                        } else {
                            &a.name
                        },
                        nw,
                    ),
                    Style::new().add_modifier(Modifier::BOLD),
                ),
                Span::raw("  "),
                Span::styled(pad(&usage, uw), style),
                Span::raw("  "),
            ]));
            let used = 4 + mw + 2 + nw + 2 + uw + 2;
            let room = w.saturating_sub(used);
            let last = out.last_mut().expect("the line just pushed");
            if nowhere.contains(&a.name) {
                let flag = format!("{}%+ · nowhere to move  ", limits::EARLY_ASK_PCT);
                let flag = fit(&flag, room);
                let left = room.saturating_sub(flag.chars().count());
                last.spans.push(Span::styled(
                    flag,
                    Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
                ));
                last.spans.push(Span::styled(fit(&sessions, left), dim()));
            } else {
                last.spans.push(Span::styled(fit(&sessions, room), dim()));
            }
        }
    }
    out
}

/// A headroom reading's colour: dim with room, yellow close, red out.
fn level_style(l: Level) -> Style {
    match l {
        Level::Ok => dim(),
        Level::Warn => Style::new().fg(Color::Yellow),
        Level::Critical => Style::new().fg(Color::Red).add_modifier(Modifier::BOLD),
    }
}

/// Lay chips left to right, starting a new line when the next one would
/// pass `w` columns; a chip is never split.
fn pack(chips: Vec<Vec<Span<'static>>>, w: usize) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let mut line = vec![Span::styled(" ", dim())];
    let mut used = 1;
    for chip in chips {
        let cw: usize = chip.iter().map(|s| s.content.chars().count()).sum();
        if used > 1 && used + cw > w {
            lines.push(Line::from(std::mem::replace(
                &mut line,
                vec![Span::styled(" ", dim())],
            )));
            used = 1;
        }
        used += cw;
        line.extend(chip);
    }
    lines.push(Line::from(line));
    lines
}

/// Render one frame.
#[allow(clippy::too_many_lines)]
pub fn render(f: &mut Frame, st: &TopState) {
    let area = f.area();
    let w = area.width as usize;
    let h = area.height as usize;
    let colors = st.colors();
    let bold = Modifier::BOLD;
    let mut out: Vec<Line> = Vec::new();

    // Header: the counts per group across every computer.
    let clock = foremain_core::session::rfc3339(st.now);
    let mut head = vec![Span::styled(
        format!(" foremain top  {} UTC   ", &clock[11..19]),
        Style::new().add_modifier(bold),
    )];
    for (g, n) in session_view::tally(&st.rows) {
        let style = if n == 0 {
            dim()
        } else {
            Style::new().fg(group_color(g)).add_modifier(bold)
        };
        head.push(Span::styled(
            format!("{} {n} {}   ", g.mark(), g.word()),
            style,
        ));
    }
    out.push(Line::from(head));

    // Each computer: its colour, session count, freshness and headroom
    // (30.8), wrapped onto more lines when they do not fit.
    let mut chips: Vec<Vec<Span>> = Vec::new();
    for (m, c) in &colors {
        let n = st
            .rows
            .iter()
            .filter(|r| &r.machine == m && !session_view::is_job(r) && !session_view::is_relay(r))
            .count();
        let fresh = st.fresh.get(m).map_or("", String::as_str);
        let mut chip = vec![Span::styled(
            format!("▌{m}"),
            Style::new().fg(*c).add_modifier(bold),
        )];
        if let Some(b) = drift_badge(st.drift.get(m).copied()) {
            chip.push(Span::styled(
                b,
                Style::new().fg(Color::Yellow).add_modifier(bold),
            ));
        }
        chip.push(Span::styled(
            format!(
                " {n} · {fresh}{}",
                if *m == st.me { " (this computer)" } else { "" }
            ),
            if fresh.contains("exit")
                || fresh.contains("no route")
                || fresh.contains("timed out")
                || fresh.starts_with("severed")
            {
                Style::new().fg(Color::Red)
            } else {
                dim()
            },
        ));
        if let Some(relay) = st
            .rows
            .iter()
            .find(|r| &r.machine == m && session_view::is_relay(r))
        {
            let (text, down) = session_view::relay_line(relay);
            chip.push(Span::styled(" · ", dim()));
            chip.push(Span::styled(
                text,
                if down {
                    Style::new().fg(Color::Red).add_modifier(bold)
                } else {
                    dim()
                },
            ));
        }
        for item in st.resources.get(m).map_or_default(Resources::headroom) {
            chip.push(Span::styled(" · ", dim()));
            chip.push(Span::styled(item.text, level_style(item.level)));
        }
        chip.push(Span::raw("   "));
        chips.push(chip);
    }
    if let Some(only) = &st.opts.only {
        chips.push(vec![Span::styled(
            format!("showing only {only} (m)"),
            Style::new().fg(Color::Yellow),
        )]);
    }
    out.extend(pack(chips, w));

    // Body.
    let lines = st.lines(w);
    let shown: Vec<usize> = lines
        .iter()
        .filter_map(|l| match l {
            VLine::Session { row, .. } => Some(*row),
            _ => None,
        })
        .collect();
    let cols = session_view::columns(&st.rows, &shown, w);
    let mut body: Vec<Line> = Vec::new();
    let mut sel_line = 0;
    for l in &lines {
        match l {
            VLine::Blank => body.push(Line::from("")),
            VLine::SummaryHead { age_min, stale } => body.push(Line::styled(
                format!(
                    " SUMMARY  {age_min} min ago{}   v hides",
                    if *stale {
                        "  (stale: no session has refreshed it)"
                    } else {
                        ""
                    }
                ),
                Style::new().add_modifier(if *stale { bold | Modifier::DIM } else { bold }),
            )),
            VLine::Digest { label, body: text } => {
                let c = match *label {
                    "needs you" => Color::Magenta,
                    "moving" => Color::Green,
                    "stuck" => Color::Red,
                    _ => Color::Cyan,
                };
                body.push(Line::from(vec![
                    Span::styled(
                        format!("   {label:<11}"),
                        Style::new().fg(c).add_modifier(bold),
                    ),
                    Span::raw(session_view::clip(text, w.saturating_sub(15)).to_owned()),
                ]));
            }
            VLine::SummaryText(t) => body.push(Line::from(format!(
                "   {}",
                session_view::clip(t, w.saturating_sub(4))
            ))),
            VLine::Group { group, count } => body.push(Line::from(vec![
                Span::styled(
                    format!(" {} {}", group.mark(), group.title()),
                    Style::new().fg(group_color(*group)).add_modifier(bold),
                ),
                Span::styled(format!("  {count}"), dim()),
            ])),
            VLine::Session {
                row,
                index,
                what,
                progress,
            } => {
                let selected = *index == st.sel;
                if selected {
                    sel_line = body.len();
                }
                body.push(session_line(
                    st,
                    &st.rows[*row],
                    what,
                    progress,
                    &cols,
                    &colors,
                    selected,
                ));
            }
            VLine::Batch {
                machine,
                account,
                note,
                names,
            } => {
                let text = match account {
                    Some(a) if !note.contains(&format!("account {a}")) => {
                        format!("{} sessions on account {a}: {note}", names.len())
                    }
                    _ => format!("{} sessions: {note}", names.len()),
                };
                body.push(Line::from(vec![
                    Span::raw("  "),
                    Span::styled("⏸ ", Style::new().fg(Color::Red).add_modifier(bold)),
                    Span::styled(
                        pad(machine, cols.machine),
                        Style::new().fg(colors.get(machine).copied().unwrap_or(Color::Cyan)),
                    ),
                    Span::raw("  "),
                    Span::styled(text.clone(), Style::new().fg(Color::Red)),
                    Span::styled(
                        format!(
                            "   {}",
                            session_view::clip(
                                &names.join(", "),
                                w.saturating_sub(text.chars().count() + cols.machine + 10)
                            )
                        ),
                        dim(),
                    ),
                ]));
            }
            VLine::Detail { kind, text } => {
                let style = match kind {
                    DetailKind::Where => dim(),
                    DetailKind::Steps => Style::new().fg(Color::Cyan),
                    DetailKind::Asked => Style::new().fg(Color::Blue),
                    DetailKind::Replied => Style::new(),
                };
                body.push(Line::styled(
                    session_view::clip(&format!("        {text}"), w.saturating_sub(1)).to_owned(),
                    style,
                ));
            }
            VLine::Quiet { count, projects } => {
                let list = projects
                    .iter()
                    .map(|(p, n)| format!("{p} {n}"))
                    .collect::<Vec<_>>()
                    .join(" · ");
                body.push(Line::styled(
                    session_view::clip(
                        &format!("    + {count} done ({QUIET_NOTE}): {list}   a shows them"),
                        w.saturating_sub(1),
                    )
                    .to_owned(),
                    dim(),
                ));
            }
            VLine::Jobs {
                running,
                queued,
                failed,
            } => body.push(Line::from(vec![
                Span::styled(" JOBS", Style::new().add_modifier(bold)),
                Span::styled(format!("  {running} running · {queued} queued · "), dim()),
                Span::styled(
                    format!("{failed} failed"),
                    if *failed > 0 {
                        Style::new().fg(Color::Red).add_modifier(bold)
                    } else {
                        dim()
                    },
                ),
            ])),
            VLine::Job { row } => body.push(job_line(st, &st.rows[*row], &cols, &colors)),
        }
    }
    if st.rows.is_empty() {
        body.push(Line::from(""));
        body.push(Line::styled("   no sessions found yet", dim()));
    }
    if !st.hide_accounts && !st.accounts.is_empty() {
        body.push(Line::from(""));
        body.extend(account_lines(st, &colors, w));
    }
    if !st.buses.is_empty() {
        body.push(Line::from(""));
        body.push(Line::styled(
            " BUSES",
            Style::new().add_modifier(Modifier::BOLD),
        ));
        body.extend(bus_rows(st));
    }

    let room = h.saturating_sub(out.len() + 1);
    let top = sel_line
        .saturating_sub(room / 3)
        .min(body.len().saturating_sub(room));
    out.extend(body.into_iter().skip(top).take(room));
    while out.len() < h.saturating_sub(1) {
        out.push(Line::from(""));
    }
    let foot = if st.flash.is_empty() {
        " ↑↓ select   enter details   o go to its tab   a done   m one computer   v summary   u accounts   q quit".to_owned()
    } else {
        format!(" {}", st.flash)
    };
    out.truncate(h.saturating_sub(1));
    out.push(Line::styled(
        format!("{foot:<w$}"),
        Style::new().add_modifier(Modifier::REVERSED),
    ));
    f.render_widget(Paragraph::new(out), area);
}

/// One other computer's rows, refreshed in the background over SSH.
#[derive(Debug, Default)]
pub struct Remote {
    doc: RemoteDoc,
    at: i64,
    err: String,
}

/// What one `top --json` document carries.
#[derive(Debug, Default)]
pub struct RemoteDoc {
    /// Its sessions.
    pub rows: Vec<Row>,
    /// Its account cache.
    pub accounts: Option<Cache>,
    /// Its bus health lines.
    pub buses: Vec<String>,
    /// Its CPU, memory and disk (30.8).
    pub resources: Option<Resources>,
}

/// Read one `top --json` document: the rows, and the accounts, bus lines
/// and resources that ride along. Rows with no computer take `host`'s name.
pub fn read_remote(host: &str, text: &str, now: i64) -> Result<RemoteDoc, String> {
    let rows = session_view::parse_remote(text, now)?
        .into_iter()
        .map(|mut x| {
            if x.machine.is_empty() {
                host.clone_into(&mut x.machine);
            }
            x
        })
        .collect();
    let v = serde_json::from_str::<serde_json::Value>(text).ok();
    let accounts = v
        .as_ref()
        .and_then(|v| v.get("accounts").cloned())
        .and_then(|a| serde_json::from_value::<Cache>(a).ok());
    let buses = v
        .as_ref()
        .and_then(|v| v.get("buses").cloned())
        .and_then(|b| serde_json::from_value::<Vec<String>>(b).ok())
        .unwrap_or_default();
    let resources = v
        .as_ref()
        .and_then(|v| v.get("resources").cloned())
        .and_then(|r| serde_json::from_value::<Resources>(r).ok());
    Ok(RemoteDoc {
        rows,
        accounts,
        buses,
        resources,
    })
}

fn spawn_remote(config: SessionsConfig, host: String, every: Duration) -> Arc<Mutex<Remote>> {
    let shared = Arc::new(Mutex::new(Remote::default()));
    let s = Arc::clone(&shared);
    std::thread::spawn(move || {
        let mut good = None;
        loop {
            let o = super::remote::rows_of(&config, &host, &mut good);
            let now = super::ctx::unix_now();
            let mut r = s.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            match o.and_then(|text| read_remote(&host, &text, now)) {
                Ok(doc) => {
                    r.doc = doc;
                    r.at = now;
                    r.err.clear();
                }
                Err(e) => session_view::clip(&e, 60).clone_into(&mut r.err),
            }
            drop(r);
            std::thread::sleep(every);
        }
    });
    shared
}

/// This computer's rows with their limit state reconciled against the
/// account cache, as `top --json` prints them.
pub fn local_rows(ctx: &Ctx, cache: Option<&Cache>) -> Vec<Row> {
    let mut rows = super::collect::snapshot(ctx);
    if let Some(c) = cache {
        session_view::reconcile_limits(
            &mut rows,
            &accounts::states(std::slice::from_ref(c), ctx.now),
        );
    }
    rows
}

/// Gather a full state: local sessions, remote ones, accounts, buses, maps
/// and the digest.
pub fn gather(ctx: &Ctx, st: &mut TopState, remotes: &[(String, Arc<Mutex<Remote>>)]) {
    if ctx.accounts_on() {
        accounts::refresh_in_background(ctx);
    }
    let local = accounts::read(ctx);
    let mut rows = local_rows(ctx, local.as_ref());
    st.accounts = local.into_iter().collect();
    st.buses = accounts::bus_lines(ctx)
        .into_iter()
        .map(|b| (ctx.machine.clone(), b))
        .collect();
    st.fresh.clear();
    st.fresh.insert(ctx.machine.clone(), "live".into());
    st.resources.clear();
    st.resources.insert(
        ctx.machine.clone(),
        crate::peripheral::resources::sample(&ctx.state, ctx.now),
    );
    for (host, r) in remotes {
        let r = r.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        rows.extend(r.doc.rows.iter().cloned());
        st.accounts.extend(r.doc.accounts.iter().cloned());
        st.buses
            .extend(r.doc.buses.iter().map(|b| (host.clone(), b.clone())));
        if let Some(res) = &r.doc.resources {
            st.resources.insert(host.clone(), res.clone());
        }
        let mut f = if r.at > 0 {
            format!("{} ago", session_view::ago(ctx.now, r.at))
        } else {
            "connecting…".into()
        };
        if !r.err.is_empty() {
            f.push_str(&format!(" ({})", r.err));
        }
        st.fresh.insert(host.clone(), f);
    }
    // Machines from the fleet store (design 45.3): a machine read over SSH
    // within `fleet.severed_after` keeps its live rows; any other machine's
    // rows come from its heartbeat, marked severed when it is too old.
    if let Some((store, severed_after)) = crate::fleet_cmd::store_for_top(ctx) {
        for f in store.machines() {
            if f.machine == ctx.machine {
                continue;
            }
            let ssh_fresh = remotes.iter().any(|(h, r)| {
                h == &f.machine
                    && r.lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .at
                        .checked_sub(ctx.now - severed_after)
                        .is_some_and(|d| d >= 0)
            });
            if ssh_fresh {
                continue;
            }
            rows.retain(|r| r.machine != f.machine);
            rows.extend(f.top.sessions.iter().cloned().map(|mut r| {
                if r.machine.is_empty() {
                    r.machine.clone_from(&f.machine);
                }
                r
            }));
            if let Some(res) = &f.top.resources {
                st.resources.insert(f.machine.clone(), res.clone());
            }
            let heard = session_view::ago(ctx.now, f.at);
            let fresh = match foremain_core::fleet::liveness(f.at, ctx.now, severed_after) {
                foremain_core::fleet::Liveness::Live(_) => format!("{heard} ago via fleet store"),
                foremain_core::fleet::Liveness::Severed(_) => {
                    format!("severed · last heard {heard} ago, frozen snapshot")
                }
            };
            st.fresh.insert(f.machine.clone(), fresh);
        }
    }
    if let Some(bus) = &ctx.config.bus {
        let published = super::recover::published_rows(ctx, bus);
        for m in super::recover::add_published(&mut rows, published) {
            st.fresh
                .entry(m)
                .or_insert_with(|| format!("via bus {bus}"));
        }
    }
    session_view::reconcile_limits(&mut rows, &accounts::states(&st.accounts, ctx.now));
    session_view::settle(&mut rows, ctx.now);
    if ctx.now - st.named.0 >= NAMED_EVERY_SECS {
        st.named = (ctx.now, named_texts(ctx));
    }
    session_view::drop_named_failures(&mut rows, &st.named.1);
    // Accounts of computers that answered with none (a job runner) are noise.
    st.accounts
        .retain(|c| !c.accounts.is_empty() || c.machine == ctx.machine);
    st.rows = rows;
    st.me.clone_from(&ctx.machine);
    st.now = ctx.now;
    st.progress = super::maps::progress(ctx);
    st.overview = super::maps::overview(ctx);
    st.drift = crate::peripheral::fleet::load(&ctx.state)
        .map_or_default(|s| crate::peripheral::fleet::badges(&s));
}

/// How often the bus and ledger are read for jobs a session named.
const NAMED_EVERY_SECS: i64 = 30;
/// The bus's last bytes read for jobs a session named.
const NAMED_BUS_BYTES: u64 = 4 * 1024 * 1024;

/// Every text a session can name a job in, with when it was written:
/// this computer's ledger entries and the recent messages on
/// `sessions.bus` (which carry every computer's ledger copies too).
fn named_texts(ctx: &Ctx) -> Vec<(i64, String)> {
    use foremain_core::continuity;
    let at = |ts: &str| foremain_core::session::parse_rfc3339(ts).unwrap_or(0);
    let mut out: Vec<(i64, String)> = super::ledger::load_all(ctx)
        .iter()
        .map(|e| (at(&e.updated), session_view::ledger_text(e)))
        .collect();
    let Some(bus) = &ctx.config.bus else {
        return out;
    };
    if let Ok(opened) = foremain_bus::ops::open(&ctx.env, &ctx.home, Some(bus)) {
        let size = opened.bus.size(foremain_core::bus::INTERNAL).unwrap_or(0);
        if let Ok((recs, _)) = opened.bus.read(
            foremain_core::bus::INTERNAL,
            size.saturating_sub(NAMED_BUS_BYTES),
        ) {
            for r in recs {
                let text = if r.event.topic == continuity::TOPIC {
                    serde_json::from_str::<continuity::Entry>(&r.event.msg)
                        .map_or_else(|_| r.event.msg.clone(), |e| session_view::ledger_text(&e))
                } else {
                    r.event.msg
                };
                out.push((at(&r.event.ts), text));
            }
        }
    }
    out
}

/// The drift badge after a computer's name: ` ≠3` when the last fleet
/// check found three rows that matter, nothing when none.
pub fn drift_badge(matters: Option<usize>) -> Option<String> {
    matters.filter(|n| *n > 0).map(|n| format!(" ≠{n}"))
}

/// The terminal device of a process (`/dev/ttys003`), from `ps`.
pub(crate) fn tty_of(pid: i64) -> Option<String> {
    let o = foremain_git::run(
        "ps",
        ["-o", "tty=", "-p", &pid.to_string()],
        None,
        Duration::from_secs(3),
    );
    let t = o.stdout()?.trim().to_owned();
    (!t.is_empty() && t != "??").then(|| format!("/dev/{t}"))
}

/// One frame as plain text, `width` columns wide, every line of it: for
/// scripts, logs and a quick look. Other computers are read once, in
/// parallel.
pub fn once(ctx: &Ctx, hosts: &[String], width: u16) -> Result<String, String> {
    let config = &ctx.config;
    let fetched: Vec<(String, Remote)> = std::thread::scope(|sc| {
        let hs: Vec<_> = hosts
            .iter()
            .map(|h| {
                sc.spawn(move || {
                    let mut good = None;
                    let now = super::ctx::unix_now();
                    let mut r = Remote::default();
                    match super::remote::rows_of(config, h, &mut good)
                        .and_then(|t| read_remote(h, &t, now))
                    {
                        Ok(doc) => {
                            r.doc = doc;
                            r.at = now;
                        }
                        Err(e) => session_view::clip(&e, 60).clone_into(&mut r.err),
                    }
                    (h.clone(), r)
                })
            })
            .collect();
        hs.into_iter().filter_map(|h| h.join().ok()).collect()
    });
    let remotes: Vec<(String, Arc<Mutex<Remote>>)> = fetched
        .into_iter()
        .map(|(h, r)| (h, Arc::new(Mutex::new(r))))
        .collect();
    let mut st = TopState {
        hosts: hosts.to_vec(),
        opts: ViewOpts {
            show_summary: true,
            ..ViewOpts::default()
        },
        sel: usize::MAX,
        ..TopState::default()
    };
    if ctx.accounts_on() {
        // One frame: read usage now when the cache is stale, rather than
        // leave it to a background thread this process will not wait for.
        let _ = accounts::refresh(ctx, false);
    }
    gather(ctx, &mut st, &remotes);
    // Tall enough for every line; trailing blank lines dropped.
    let h = u16::try_from(
        st.lines(width.into()).len()
            + st.accounts
                .iter()
                .map(|c| c.accounts.len() + 1)
                .sum::<usize>()
            + 12,
    )
    .unwrap_or(u16::MAX);
    let Ok(mut t) = ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, h));
    let Ok(_) = t.draw(|f| render(f, &st));
    let buf = t.backend().buffer().clone();
    let mut lines: Vec<String> = (0..h)
        .map(|y| {
            (0..width)
                .map(|x| buf[(x, y)].symbol().to_owned())
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect();
    let foot = lines.pop().unwrap_or_default();
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    let _ = foot;
    Ok(lines.join("\n"))
}

/// Run the live view until the person quits.
pub fn run(ctx: &Ctx, hosts: &[String]) -> Result<(), String> {
    let remotes: Vec<(String, Arc<Mutex<Remote>>)> = hosts
        .iter()
        .map(|h| {
            (
                h.clone(),
                spawn_remote(ctx.config.clone(), h.clone(), Duration::from_secs(10)),
            )
        })
        .collect();
    let mut st = TopState {
        hosts: hosts.to_vec(),
        opts: ViewOpts {
            show_summary: true,
            ..ViewOpts::default()
        },
        ..TopState::default()
    };
    let in_tmux = ctx.env.get("TMUX").is_some();
    let terminal_opener =
        super::terminal::pick(None, ctx.config.terminal.as_deref(), &ctx.home, in_tmux).ok();
    let mut terminal = ratatui::init();
    let mut last_minute = -1;
    let result = (|| -> Result<(), String> {
        loop {
            let ctx = Ctx::from_process()?;
            gather(&ctx, &mut st, &remotes);
            let minute = ctx.now / 60;
            st.sample(minute != last_minute);
            last_minute = minute;
            let width = terminal.size().map_or(100, |s| s.width as usize);
            let n = st.sessions(width).len();
            st.sel = st.sel.min(n.saturating_sub(1));
            terminal
                .draw(|f| render(f, &st))
                .map_err(|e| e.to_string())?;
            if event::poll(Duration::from_secs(2)).map_err(|e| e.to_string())?
                && let Event::Key(k) = event::read().map_err(|e| e.to_string())?
                && k.kind == KeyEventKind::Press
            {
                match key(&mut st, k.code, width) {
                    Action::Quit => return Ok(()),
                    Action::Focus { tab, pid } => {
                        let Some(t) = &terminal_opener else {
                            st.flash = "no terminal to focus: set sessions.terminal".into();
                            continue;
                        };
                        let r = match (&tab, pid.and_then(tty_of)) {
                            (Some(name), _) => t.focus(name),
                            (None, Some(tty)) => t.focus_tty(&tty),
                            (None, None) => {
                                Err("its tab has no name and its process has no terminal".into())
                            }
                        };
                        if let Err(e) = r {
                            st.flash = format!(
                                "could not bring its tab forward: {}",
                                session_view::clip(&e, 80)
                            );
                        }
                    }
                    Action::None => {}
                }
            }
        }
    })();
    ratatui::restore();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_drift_badge_shows_only_rows_that_matter() {
        assert_eq!(drift_badge(Some(3)).as_deref(), Some(" ≠3"));
        assert_eq!(drift_badge(Some(0)), None);
        assert_eq!(drift_badge(None), None);
    }
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    const NOW: i64 = 1_800_000_000;
    const FIX: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/sessions/top");

    #[test]
    fn the_accounts_table_names_each_accounts_sessions_and_flags_nowhere_to_move() {
        let mut st = fixture();
        st.accounts = vec![serde_json::from_str(r#"{"schema":"accounts.v1","machine":"laptop","collected_at":1,"accounts":[
            {"harness":"claude-code","account":"a@example.com","home":"/h/.claude","sessions":[],"name":"default","usage_at":1,
             "limits":[{"name":"5h","used_percent":40.0,"maxed":false,"resets":"","seen_at":1},{"name":"week","used_percent":85.0,"maxed":false,"resets":"","seen_at":1}]},
            {"harness":"claude-code","account":"b@example.com","home":"/h/.claude-acct-b","sessions":[],"name":"b","usage_at":1,
             "limits":[{"name":"5h","used_percent":10.0,"maxed":false,"resets":"","seen_at":1},{"name":"week","used_percent":93.0,"maxed":false,"resets":"","seen_at":1}]}]}"#).unwrap()];
        // The fixture's laptop sessions run on `default`.
        let names: Vec<String> = st
            .rows
            .iter()
            .filter(|r| r.machine == "laptop" && r.account.as_deref() == Some("default"))
            .map(row_name)
            .collect();
        assert!(names.len() >= 2, "{names:?}");
        let text: Vec<String> = account_lines(&st, &BTreeMap::new(), 240)
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();
        let default = text.iter().find(|l| l.contains("default")).unwrap();
        // Week and 5-hour use, the sessions by name, and the early-ask flag:
        // b is past the ceiling (90%), so default's sessions have nowhere to go.
        assert!(
            default.contains("85") && default.contains("40"),
            "{default}"
        );
        assert!(
            default.contains(&format!("{} sessions: ", names.len())),
            "{default}"
        );
        for n in &names {
            assert!(default.contains(n.as_str()), "{n} in {default}");
        }
        assert!(default.contains("nowhere to move"), "{default}");
        let b = text.iter().find(|l| l.contains(" b ")).unwrap();
        assert!(b.contains("no sessions") && !b.contains("nowhere"), "{b}");
        // A narrow terminal cuts the list, never the line's start.
        let narrow: Vec<String> = account_lines(&st, &BTreeMap::new(), 70)
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();
        assert!(narrow.iter().all(|l| l.chars().count() <= 70), "{narrow:?}");
    }

    /// The recorded fixture: three computers' `top --json` documents, as the
    /// view reads them over SSH.
    fn fixture() -> TopState {
        let mut st = TopState {
            me: "laptop".into(),
            now: NOW,
            opts: ViewOpts {
                show_summary: true,
                ..ViewOpts::default()
            },
            hosts: vec!["buildbox".into(), "runner".into()],
            ..TopState::default()
        };
        for m in ["laptop", "buildbox", "runner"] {
            let text = std::fs::read_to_string(format!("{FIX}/{m}.json")).unwrap();
            let doc = read_remote(m, &text, NOW).unwrap();
            st.rows.extend(doc.rows);
            st.accounts.extend(doc.accounts);
            st.buses
                .extend(doc.buses.into_iter().map(|b| (m.to_owned(), b)));
            if let Some(r) = doc.resources {
                st.resources.insert(m.to_owned(), r);
            }
            st.fresh.insert(
                m.into(),
                if m == "laptop" {
                    "live".into()
                } else {
                    "4s ago".into()
                },
            );
        }
        session_view::reconcile_limits(&mut st.rows, &accounts::states(&st.accounts, NOW));
        session_view::settle(&mut st.rows, NOW);
        st.accounts.retain(|c| !c.accounts.is_empty());
        st.overview = serde_json::from_str(&format!(
            r#"{{"at":{},"digest":{{"needs":[{{"session":"release prep","what":"approve the push"}}],"moving":[{{"session":"Parser rewrite","what":"tests green"}}]}}}}"#,
            (NOW - 120) * 1000
        ))
        .unwrap();
        st
    }

    fn screen(st: &TopState, w: u16, h: u16) -> Vec<String> {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        t.draw(|f| render(f, st)).unwrap();
        let buf = t.backend().buffer().clone();
        (0..h)
            .map(|y| {
                (0..w)
                    .map(|x| buf[(x, y)].symbol().to_owned())
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect()
    }

    #[test]
    fn buses_draw_one_row_per_bus_and_peer_coloured_by_direction() {
        let st = TopState {
            me: "laptop".into(),
            now: NOW,
            buses: vec![
                ("laptop".into(), "ops · cloud · not joined yet".into()),
                ("laptop".into(), "ops · desktop · desktop → laptop 28s ago · laptop → desktop 40s ago · 2 reconnect(s) in 1h".into()),
                (
                    "laptop".into(),
                    "WARN docs · desktop · desktop → laptop 6m ago (slow) · laptop → desktop NOT ARRIVING 18m · repair redial 10s ago".into(),
                ),
                ("buildbox".into(), "bus team-bus: last from buildbox 1m".into()),
            ],
            ..TopState::default()
        };
        let s = screen(&st, 120, 12);
        let at = pos(&s, " BUSES");
        let rows = &s[at + 1..at + 5];
        assert!(
            rows[0].contains("ops")
                && rows[0].contains("cloud")
                && rows[0].contains("not joined yet"),
            "{rows:?}"
        );
        assert!(
            rows[1].contains("desktop → laptop 28s ago")
                && rows[1].contains("laptop → desktop 40s ago"),
            "{rows:?}"
        );
        assert!(
            rows[2].contains("laptop → desktop NOT ARRIVING 18m")
                && rows[2].contains("repair redial"),
            "{rows:?}"
        );
        assert!(
            rows[3].contains("buildbox:") && rows[3].contains("team-bus"),
            "{rows:?}"
        );
        // Columns line up: each "from" starts at the same place.
        assert_eq!(rows[1].find('→'), rows[2].find('→'), "{rows:?}");

        let lines = bus_rows(&st);
        let colour = |row: usize, text: &str| {
            lines[row]
                .spans
                .iter()
                .find(|sp| sp.content.contains(text))
                .and_then(|sp| sp.style.fg)
        };
        assert_eq!(colour(0, "not joined yet"), Some(Color::DarkGray));
        assert_eq!(colour(1, "desktop → laptop 28s"), Some(Color::Green));
        assert_eq!(colour(1, "laptop → desktop 40s"), Some(Color::Green));
        assert_eq!(colour(1, "reconnect(s)"), Some(Color::Yellow));
        assert_eq!(colour(2, "(slow)"), Some(Color::Yellow));
        assert_eq!(colour(2, "NOT ARRIVING"), Some(Color::Red));
    }

    fn pos(s: &[String], needle: &str) -> usize {
        s.iter()
            .position(|l| l.contains(needle))
            .unwrap_or_else(|| panic!("{needle} not on screen:\n{}", s.join("\n")))
    }

    #[test]
    fn the_computers_line_shows_each_machines_headroom() {
        let st = fixture();
        let s = screen(&st, 132, 44);
        let head = s[1..3].join("\n");
        assert!(
            head.contains("live (this computer) · load 12/8 · mem 3.0G free · / 50%"),
            "{head}"
        );
        // The disk that most needs a person: filling within two hours wins
        // over the fuller one.
        assert!(
            head.contains("· load 9/16 · mem 41G free · /scratch full in 1h40m"),
            "{head}"
        );
        // A computer that sent no resources shows none.
        let runner = head
            .split("▌runner")
            .nth(1)
            .and_then(|r| r.split(['▌', '\n']).next())
            .unwrap();
        assert!(!runner.contains("load"), "{runner}");
        // Narrow: chips wrap whole, never cut; the body still starts below.
        let n = screen(&st, 80, 44);
        assert!(
            n[1..5].iter().any(|l| l.contains("/scratch full in 1h40m")),
            "{}",
            n.join("\n")
        );
        assert!(n.iter().all(|l| l.chars().count() <= 80));
        assert!(pos(&n, "◆ NEEDS YOU") > pos(&n, "▌runner"));
    }

    #[test]
    fn first_screen_reads_most_important_first() {
        let s = screen(&fixture(), 132, 44);
        let text = s.join("\n");
        assert!(
            s[0].starts_with(" foremain top  ") && s[0].contains("◆ 1 need you"),
            "{}",
            s[0]
        );
        // Sessions only, in the order need you · working · waiting ·
        // stalled · done, then stopped.
        let head = [
            "◆ 1 need you",
            "● 2 working",
            "○ 1 waiting",
            "! 2 stalled",
            "✓ 3 done",
            "⏸ 3 stopped",
        ];
        let at: Vec<usize> = head
            .iter()
            .map(|h| s[0].find(h).unwrap_or_else(|| panic!("{h} in {}", s[0])))
            .collect();
        assert!(at.windows(2).all(|p| p[0] < p[1]), "{}", s[0]);
        let computers = s[1..3].join("\n");
        assert!(
            ["▌laptop", "▌buildbox", "▌runner"]
                .iter()
                .all(|m| computers.contains(m)),
            "{computers}"
        );
        // Groups in order, then the jobs, the accounts and the buses.
        let order = [
            pos(&s, "◆ NEEDS YOU"),
            pos(&s, "● WORKING"),
            pos(&s, "! STALLED"),
            pos(&s, "⏸ STOPPED"),
            pos(&s, "○ WAITING ON SOMETHING ALIVE"),
            pos(&s, "✓ DONE"),
            pos(&s, " JOBS"),
            pos(&s, " ACCOUNTS"),
            pos(&s, " BUSES"),
        ];
        assert!(order.windows(2).all(|p| p[0] < p[1]), "{text}");
        // Names are short and plain; never a raw prompt.
        assert!(text.contains("release prep"));
        assert!(text.contains("Parser rewrite for the widget DSL"));
        assert!(!text.contains("User instruction"), "{text}");
        assert!(
            !text.contains("widgets-3f"),
            "no automatic <repo>-<hex> names"
        );
        // A stalled session says why, a waiting one on what and when.
        let login = pos(&s, "Fix the login redirect");
        assert!(login > pos(&s, "! STALLED") && login < pos(&s, "⏸ STOPPED"));
        assert!(
            s[login].contains("job build-15 failed · exit 143 · error: test harness"),
            "{}",
            s[login]
        );
        assert!(
            s[pos(&s, "Docs rewrite")]
                .contains("idle with nothing pending · holds branch track/docs")
        );
        assert!(s[pos(&s, "Nightly soak")].contains("waits on wake: check the soak · next 12:20Z"));
        // Jobs have their own section: never under a session heading, the
        // relay a service line in its computer's chip, a finished job gone
        // after 10 minutes.
        let jobs = pos(&s, " JOBS");
        assert!(
            s[jobs].contains("1 running · 1 queued · 1 failed"),
            "{}",
            s[jobs]
        );
        // A job's own line: its mark, then its computer.
        let line = |j: &str| {
            s.iter()
                .position(|l| l.starts_with("  ") && l.contains("runner") && l.contains(j))
                .unwrap_or_else(|| panic!("{j}\n{text}"))
        };
        for j in ["job build-17", "job build-18", "job build-15"] {
            assert!(line(j) > jobs, "{j}\n{text}");
        }
        assert!(s[line("job build-15")].starts_with("  ✗ runner"));
        assert!(!text.contains("job build-12"), "finished an hour ago");
        assert!(!text.contains("queue relay"), "the relay is not a row");
        let chips = s[1..4].join("\n");
        assert!(chips.contains("relay up · slots 1/6 · queued 1"), "{chips}");
        // Stopped sessions on one used-up account: one line, with the reset.
        let batch = pos(
            &s,
            "2 sessions: account team: week 100% · resets Dec 4 3:59am UTC",
        );
        assert!(s[batch].contains("buildbox"));
        // One accounts table, one line per account, no repeats.
        assert_eq!(s.iter().filter(|l| l.contains(" ACCOUNTS")).count(), 1);
        assert_eq!(
            s.iter()
                .filter(|l| l.contains("default") && l.contains("week 64%"))
                .count(),
            1
        );
        assert!(text.contains("⏸ week 100% · resets Dec 4 3:59am UTC"));
        // Done sessions fold into one line.
        assert!(
            text.contains("+ 3 done (nothing pending, no open work): "),
            "{text}"
        );
        assert!(s.last().unwrap().contains("o go to its tab"));
    }

    #[test]
    fn columns_line_up() {
        let s = screen(&fixture(), 132, 44);
        // Session lines; job lines below JOBS leave the project blank.
        let jobs = pos(&s, " JOBS");
        let rows: Vec<&String> = s[..jobs]
            .iter()
            .filter(|l| {
                ["  ◆ ", "  ● ", "  ○ ", "  ? "]
                    .iter()
                    .any(|m| l.starts_with(m))
            })
            .collect();
        assert!(rows.len() >= 5, "{}", s.join("\n"));
        // The name column starts at the same place on every session line.
        let starts: Vec<usize> = rows
            .iter()
            .map(|l| {
                let chars: Vec<char> = l.chars().collect();
                // After mark, machine and project columns: find the third run of two spaces.
                let mut runs = 0;
                let mut i = 4;
                while i + 1 < chars.len() {
                    if chars[i] != ' ' && chars[i + 1] == ' ' && chars.get(i + 2) == Some(&' ') {
                        runs += 1;
                        i += 2;
                        while i < chars.len() && chars[i] == ' ' {
                            i += 1;
                        }
                        if runs == 2 {
                            return i;
                        }
                        continue;
                    }
                    i += 1;
                }
                0
            })
            .collect();
        assert!(
            starts.windows(2).all(|p| p[0] == p[1]),
            "{starts:?}\n{}",
            s.join("\n")
        );
    }

    #[test]
    fn limits_come_from_current_usage_not_old_transcript_lines() {
        let st = fixture();
        let old = st
            .rows
            .iter()
            .find(|r| r.session_id == "old-notice")
            .unwrap();
        assert_eq!(old.state, View::Idle, "its account has room again");
        let unknown = st
            .rows
            .iter()
            .find(|r| r.session_id == "from-newer")
            .unwrap();
        assert_eq!(unknown.state, View::Unknown);
        let s = screen(&st, 132, 44).join("\n");
        assert!(
            s.contains("state not readable by this version of foremain"),
            "{s}"
        );
    }

    #[test]
    fn keys_open_fold_filter_and_focus() {
        let mut st = fixture();
        assert_eq!(key(&mut st, KeyCode::Enter, 132), Action::None);
        let s = screen(&st, 132, 50).join("\n");
        assert!(
            s.contains("asked:   "),
            "enter opens the selected session:\n{s}"
        );
        assert!(s.contains("tab \"release prep\""));
        key(&mut st, KeyCode::Enter, 132);
        assert!(
            !screen(&st, 132, 50).join("\n").contains("asked:"),
            "enter closes it"
        );
        key(&mut st, KeyCode::Char('a'), 132);
        assert!(
            !screen(&st, 132, 50).join("\n").contains("+ 3 done"),
            "a shows done sessions"
        );
        key(&mut st, KeyCode::Char('u'), 132);
        assert!(!screen(&st, 132, 50).join("\n").contains(" ACCOUNTS"));
        key(&mut st, KeyCode::Char('v'), 132);
        assert!(!screen(&st, 132, 50).join("\n").contains("SUMMARY"));
        // o on this computer's session asks for its tab.
        assert_eq!(
            key(&mut st, KeyCode::Char('o'), 132),
            Action::Focus {
                tab: Some("release prep".into()),
                pid: Some(4242)
            }
        );
        // o on another computer's session says why not (the second working
        // session runs on buildbox).
        key(&mut st, KeyCode::Down, 132);
        key(&mut st, KeyCode::Down, 132);
        assert_eq!(key(&mut st, KeyCode::Char('o'), 132), Action::None);
        assert!(
            st.flash
                .contains("o brings forward tabs on this computer only"),
            "{}",
            st.flash
        );
        key(&mut st, KeyCode::Char('m'), 132);
        let s = screen(&st, 132, 50).join("\n");
        assert!(s.contains("showing only laptop") && !s.contains("job build-17"));
        assert_eq!(key(&mut st, KeyCode::Char('q'), 132), Action::Quit);
    }

    #[test]
    fn narrow_screens_drop_columns_not_rows() {
        let s = screen(&fixture(), 80, 44);
        let text = s.join("\n");
        assert!(
            text.contains("release prep") && text.contains("job build-17"),
            "{text}"
        );
        assert!(s.iter().all(|l| l.chars().count() <= 80));
    }
}
