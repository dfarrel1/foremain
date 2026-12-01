//! `foremain top`: the live session view (design 8.1), a `ratatui` front end
//! over the layout `foremain_core::session_view` decides.
//!
//! One colour per computer, on its header chip, its heading bar and the
//! gutter of every row it owns; the heading of the computer whose rows are
//! on screen stays pinned at the top while they scroll.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foremain_core::session_view::{
    self, DetailKind, Line as VLine, Overview, Progress, QUIET_NOTE, Row, View, ViewOpts,
};
use ratatui::Frame;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::ctx::Ctx;

/// The palette, one colour per computer in display order.
pub const PALETTE: [Color; 5] = [
    Color::Cyan,
    Color::Magenta,
    Color::Blue,
    Color::Green,
    Color::Yellow,
];

fn view_color(v: View) -> Color {
    match v {
        View::Busy => Color::Green,
        View::Ask => Color::Magenta,
        View::Idle => Color::Yellow,
        View::Limit => Color::Red,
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
    /// One line per harness account, every computer.
    pub accounts: Vec<String>,
}

impl TopState {
    fn colors(&self) -> BTreeMap<String, Color> {
        let all = session_view::machine_order(
            self.rows
                .iter()
                .map(|r| r.machine.clone())
                .chain(self.hosts.iter().cloned()),
            &self.me,
        );
        all.into_iter()
            .enumerate()
            .map(|(i, m)| (m, PALETTE[i % PALETTE.len()]))
            .collect()
    }

    /// Lines of the body: the digest (when shown) and the session list.
    pub fn lines(&self, width: usize) -> Vec<VLine> {
        let mut v = if self.opts.show_summary {
            session_view::digest_lines(&self.overview, self.now)
        } else {
            Vec::new()
        };
        v.extend(session_view::layout(
            &self.rows,
            &self.me,
            &self.opts,
            self.now,
            &self.fresh,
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
                .or_insert_with(|| vec![None; 10]);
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
    /// Bring this session's tab to the front.
    Focus(String),
}

/// Apply one key.
pub fn key(st: &mut TopState, code: KeyCode, width: usize) -> Action {
    let sessions = st.sessions(width);
    let n = sessions.len();
    let current = sessions
        .get(st.sel.min(n.saturating_sub(1)))
        .map(|i| st.rows[*i].clone());
    let k = |r: &Row| format!("{}/{}", r.machine, r.session_id);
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
        }
        KeyCode::Char('o') => {
            if let Some(r) = current
                && r.machine == st.me
            {
                return Action::Focus(r.label);
            }
        }
        _ => {}
    }
    Action::None
}

fn tally_text(t: &[(View, usize)], words: bool) -> String {
    t.iter()
        .map(|(v, c)| {
            if words {
                format!("{} {c} {}", v.mark(), v.word())
            } else {
                format!("{}{c}", v.mark())
            }
        })
        .collect::<Vec<_>>()
        .join(if words { "   " } else { " " })
}

/// Render one frame.
#[allow(clippy::too_many_lines, clippy::many_single_char_names)]
pub fn render(f: &mut Frame, st: &TopState) {
    let area = f.area();
    let w = area.width as usize;
    let h = area.height as usize;
    let colors = st.colors();
    let bold = Modifier::BOLD;
    let mut out: Vec<Line> = Vec::new();

    // Header: counts across every computer.
    let count = |v: View| st.rows.iter().filter(|r| r.state == v).count();
    let clock = foremain_core::session::rfc3339(st.now);
    let mut head = vec![Span::styled(
        format!(" sessions  {} UTC  ", &clock[11..19]),
        Style::new().add_modifier(bold),
    )];
    for v in View::ALL {
        head.push(Span::styled(
            format!("{} {} {}  ", v.mark(), count(v), v.word()),
            Style::new().fg(view_color(v)).add_modifier(bold),
        ));
    }
    out.push(Line::from(head));

    // One chip per computer.
    let mut chips = Vec::new();
    for (m, c) in &colors {
        let mine: Vec<&Row> = st.rows.iter().filter(|r| &r.machine == m).collect();
        let t: Vec<(View, usize)> = View::ALL
            .iter()
            .map(|v| (*v, mine.iter().filter(|r| r.state == *v).count()))
            .filter(|(_, n)| *n > 0)
            .collect();
        chips.push(Span::styled(
            format!(
                " ▌{m}{}  {}  {}   ",
                if *m == st.me { " (this computer)" } else { "" },
                tally_text(&t, false),
                st.fresh.get(m).map_or("", String::as_str)
            ),
            Style::new().fg(*c).add_modifier(bold),
        ));
    }
    if let Some(only) = &st.opts.only {
        chips.push(Span::styled(
            format!("showing only {only}"),
            Style::new().add_modifier(Modifier::DIM),
        ));
    }
    out.push(Line::from(chips));
    // One line per harness account.
    for a in &st.accounts {
        let style = if a.starts_with("MAXED") || a.starts_with("WARN") {
            Style::new().add_modifier(bold)
        } else {
            Style::new().add_modifier(Modifier::DIM)
        };
        out.push(Line::from(Span::styled(format!(" {a}"), style)));
    }

    // Body.
    let lines = st.lines(w);
    let mut body: Vec<(Line, Option<String>, bool)> = Vec::new(); // line, owning machine, is heading
    let mut headings: BTreeMap<String, usize> = BTreeMap::new();
    let mut sel_line = 0;
    for l in &lines {
        match l {
            VLine::Blank => body.push((Line::from(""), None, false)),
            VLine::SummaryHead { age_min, stale } => body.push((
                Line::styled(
                    format!(
                        " SUMMARY  {age_min} min ago{}   v hides",
                        if *stale {
                            "  (stale: no session has refreshed it)"
                        } else {
                            ""
                        }
                    ),
                    Style::new().add_modifier(if *stale { bold | Modifier::DIM } else { bold }),
                ),
                None,
                false,
            )),
            VLine::Digest { label, body: text } => {
                let c = match *label {
                    "needs you" => Color::Magenta,
                    "moving" => Color::Green,
                    "stuck" => Color::Yellow,
                    _ => Color::Cyan,
                };
                let s = format!("  {label:<11}{text}");
                body.push((
                    Line::styled(
                        session_view::clip(&s, w.saturating_sub(2)).to_owned(),
                        Style::new().fg(c),
                    ),
                    None,
                    false,
                ));
            }
            VLine::SummaryText(t) => body.push((
                Line::from(format!("  {}", session_view::clip(t, w.saturating_sub(4)))),
                None,
                false,
            )),
            VLine::Machine {
                name,
                me,
                tally,
                fresh,
            } => {
                let c = colors.get(name).copied().unwrap_or(Color::Cyan);
                headings.insert(name.clone(), body.len());
                let text = format!(
                    " {}{}   {}   ({fresh})",
                    name.to_uppercase(),
                    if *me { "  · this computer" } else { "" },
                    tally_text(tally, true)
                );
                body.push((
                    Line::styled(
                        format!("{text:<w$}"),
                        Style::new().fg(c).add_modifier(bold | Modifier::REVERSED),
                    ),
                    Some(name.clone()),
                    true,
                ));
            }
            VLine::Project {
                machine,
                name,
                tally,
                quiet,
            } => body.push((
                Line::styled(
                    format!(
                        "  {name}  {}{}",
                        tally_text(tally, false),
                        if *quiet > 0 {
                            format!("   + {quiet} quiet")
                        } else {
                            String::new()
                        }
                    ),
                    Style::new().fg(Color::Cyan).add_modifier(bold),
                ),
                Some(machine.clone()),
                false,
            )),
            VLine::Session {
                row,
                index,
                progress,
            } => {
                let r = &st.rows[*row];
                let selected = *index == st.sel;
                if selected {
                    sel_line = body.len();
                }
                let spark: String = st
                    .history
                    .get(&format!("{}/{}", r.machine, r.session_id))
                    .map_or_default(|h| {
                        h.iter()
                            .map(|c| match c {
                                None => ' ',
                                Some(true) => '█',
                                Some(false) => '▁',
                            })
                            .collect()
                    });
                let spoke = if r.spoke > 0 { r.spoke } else { r.active };
                let right = format!(
                    "{}{} ago  {spark}",
                    if progress.is_empty() {
                        String::new()
                    } else {
                        format!("{progress}  ")
                    },
                    session_view::ago(st.now, spoke)
                );
                let room = w.saturating_sub(right.chars().count() + 10).max(10);
                let name = session_view::clip(&r.label, room);
                let pad = room.saturating_sub(name.chars().count());
                let mut style = Style::new().fg(view_color(r.state)).add_modifier(bold);
                if selected {
                    style = style.add_modifier(Modifier::REVERSED);
                }
                let text = format!("    {} {name}{}  {right}", r.state.mark(), " ".repeat(pad));
                body.push((
                    Line::styled(
                        if selected {
                            format!("{text:<w$}")
                        } else {
                            text
                        },
                        style,
                    ),
                    Some(r.machine.clone()),
                    false,
                ));
            }
            VLine::Detail {
                machine,
                kind,
                text,
            } => {
                let style = match kind {
                    DetailKind::Second | DetailKind::Where => {
                        Style::new().add_modifier(Modifier::DIM)
                    }
                    DetailKind::Steps => Style::new().fg(Color::Cyan),
                    DetailKind::Asked => Style::new().fg(Color::Blue),
                    DetailKind::Replied => Style::new(),
                };
                let t = format!("        {text}");
                body.push((
                    Line::styled(
                        session_view::clip(&t, w.saturating_sub(2)).to_owned(),
                        style,
                    ),
                    Some(machine.clone()),
                    false,
                ));
            }
            VLine::QuietNote => body.push((
                Line::styled(
                    format!("   {QUIET_NOTE}"),
                    Style::new().add_modifier(Modifier::DIM),
                ),
                None,
                false,
            )),
        }
    }
    let room = h.saturating_sub(3);
    let top = sel_line
        .saturating_sub(room / 3)
        .min(body.len().saturating_sub(room));
    let mut view: Vec<(Line, Option<String>, bool)> =
        body.iter().skip(top).take(room).cloned().collect();
    // Pin the heading of the computer whose rows are on screen.
    if let Some(first) = view.iter().find_map(|(_, m, _)| m.clone())
        && let Some(&hi) = headings.get(&first)
        && hi < top
    {
        view.insert(0, body[hi].clone());
        view.truncate(room);
    }
    for (line, mach, heading) in view {
        match mach {
            Some(m) if !heading => {
                let c = colors.get(&m).copied().unwrap_or(Color::Cyan);
                let mut spans = vec![Span::styled("▌", Style::new().fg(c).add_modifier(bold))];
                let style = line.style;
                for s in line.spans {
                    spans.push(Span::styled(s.content, style.patch(s.style)));
                }
                out.push(Line::from(spans));
            }
            _ => out.push(line),
        }
    }
    while out.len() < h.saturating_sub(1) {
        out.push(Line::from(""));
    }
    let foot = " ↑↓ select   space open/close   o open its tab   a all/recent   v summary   m computer   q quit ";
    out.truncate(h.saturating_sub(1));
    out.push(Line::styled(
        format!("{foot:<w$}"),
        Style::new().add_modifier(Modifier::REVERSED),
    ));
    f.render_widget(Paragraph::new(out), area);
}

/// One other computer's sessions, refreshed in the background over SSH.
#[derive(Debug, Default)]
pub struct Remote {
    rows: Vec<Row>,
    accounts: Vec<String>,
    at: i64,
    err: String,
}

fn spawn_remote(host: String, cmd: String, every: Duration) -> Arc<Mutex<Remote>> {
    let shared = Arc::new(Mutex::new(Remote::default()));
    let s = Arc::clone(&shared);
    std::thread::spawn(move || {
        loop {
            let o = foremain_git::run(
                "ssh",
                ["-o", "BatchMode=yes", "-o", "ConnectTimeout=5", &host, &cmd],
                None,
                Duration::from_secs(25),
            );
            let now = super::ctx::unix_now();
            let mut r = s.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            match o {
                foremain_git::Outcome::Success(out) => {
                    match session_view::parse_remote(&out.stdout, now) {
                        Ok(rows) => {
                            r.rows = rows
                                .into_iter()
                                .map(|mut x| {
                                    if x.machine.is_empty() {
                                        x.machine.clone_from(&host);
                                    }
                                    x
                                })
                                .collect();
                            r.accounts = serde_json::from_str::<serde_json::Value>(&out.stdout)
                                .ok()
                                .and_then(|v| v.get("accounts").cloned())
                                .and_then(|a| {
                                    serde_json::from_value::<super::accounts::Cache>(a).ok()
                                })
                                .map_or_else(Vec::new, |c| super::accounts::lines(&c, now));
                            r.at = now;
                            r.err.clear();
                        }
                        Err(e) => {
                            r.err = format!("unreadable output: {}", session_view::clip(&e, 50));
                        }
                    }
                }
                other => {
                    session_view::clip(&crate::tools::common::describe("ssh", &other), 60)
                        .clone_into(&mut r.err);
                }
            }
            drop(r);
            std::thread::sleep(every);
        }
    });
    shared
}

/// Gather a full state: local sessions, remote ones, the bus, maps and the
/// digest.
pub fn gather(ctx: &Ctx, st: &mut TopState, remotes: &[(String, Arc<Mutex<Remote>>)]) {
    let mut rows = super::collect::snapshot(ctx);
    super::accounts::refresh_in_background(ctx);
    st.accounts =
        super::accounts::read(ctx).map_or_else(Vec::new, |c| super::accounts::lines(&c, ctx.now));
    st.accounts.extend(super::accounts::bus_lines(ctx));
    st.fresh.clear();
    st.fresh.insert(ctx.machine.clone(), "live".into());
    for (host, r) in remotes {
        let r = r.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        rows.extend(r.rows.iter().cloned());
        st.accounts.extend(r.accounts.iter().cloned());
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
    if let Some(bus) = &ctx.config.bus {
        let covered: Vec<String> = rows.iter().map(|r| r.machine.clone()).collect();
        for r in super::recover::published_rows(ctx, bus) {
            if !covered.contains(&r.machine) {
                st.fresh
                    .entry(r.machine.clone())
                    .or_insert_with(|| format!("via bus {bus}"));
                rows.push(r);
            }
        }
    }
    st.rows = rows;
    st.me.clone_from(&ctx.machine);
    st.now = ctx.now;
    st.progress = super::maps::progress(ctx);
    st.overview = super::maps::overview(ctx);
}

/// Run the live view until the person quits.
pub fn run(hosts: &[String], remote_cmd: &str) -> Result<(), String> {
    let remotes: Vec<(String, Arc<Mutex<Remote>>)> = hosts
        .iter()
        .map(|h| {
            (
                h.clone(),
                spawn_remote(h.clone(), remote_cmd.to_owned(), Duration::from_secs(10)),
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
    let term_ctx = Ctx::from_process()?;
    let in_tmux = term_ctx.env.get("TMUX").is_some();
    let terminal_opener = super::terminal::pick(
        None,
        term_ctx.config.terminal.as_deref(),
        &term_ctx.home,
        in_tmux,
    )
    .ok();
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
                    Action::Focus(name) => {
                        if let Some(t) = &terminal_opener {
                            let _ = t.focus(&name);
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
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    const NOW: i64 = 1_800_000_000;

    fn row(m: &str, id: &str, state: View, ago: i64, named: bool, cwd: &str) -> Row {
        Row {
            machine: m.into(),
            harness: "claude-code".into(),
            session_id: id.into(),
            label: id.into(),
            state,
            named,
            cwd: cwd.into(),
            repo: None,
            active: NOW - ago,
            spoke: NOW - ago,
            last_prompt: format!("prompt of {id}"),
            last_said: format!("reply of {id}"),
            pid: None,
            cpu: 0.0,
            rss: 0,
            waiting_for: None,
        }
    }

    fn state() -> TopState {
        let w = "/srv/src/example.com/acme/widgets";
        let mut fresh = BTreeMap::new();
        fresh.insert("host-a".into(), "live".into());
        fresh.insert("host-b".into(), "12s ago".into());
        TopState {
            rows: vec![
                row("host-a", "api-refactor", View::Busy, 30, true, w),
                row("host-a", "needs-perm", View::Ask, 400, false, w),
                row("host-a", "old-idle", View::Idle, 9000, false, w),
                row("host-b", "gadget-tests", View::Idle, 300, false, "/opt/gadgets"),
            ],
            me: "host-a".into(),
            opts: ViewOpts { show_summary: true, ..ViewOpts::default() },
            fresh,
            now: NOW,
            overview: serde_json::from_str(&format!(
                r#"{{"at":{},"digest":{{"needs":[{{"session":"needs-perm","what":"approve the push"}}],"moving":[{{"session":"api-refactor","what":"tests green"}}]}}}}"#,
                (NOW - 120) * 1000
            ))
            .unwrap(),
            ..TopState::default()
        }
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
    fn snapshot_groups_digest_and_fold() {
        let s = screen(&state(), 110, 24);
        let text = s.join("\n");
        assert!(
            s[0].starts_with(" sessions  ")
                && s[0].contains("◆ 1 need you")
                && s[0].contains("● 1 working")
        );
        assert!(s[1].contains("▌host-a (this computer)") && s[1].contains("▌host-b"));
        assert!(text.contains(" SUMMARY  2 min ago   v hides"), "{text}");
        let digest: Vec<&String> = s
            .iter()
            .filter(|l| l.starts_with("  needs you") || l.starts_with("  moving"))
            .collect();
        assert_eq!(digest.len(), 2, "one line per category:\n{text}");
        assert!(text.contains(" HOST-A  · this computer"));
        // needs-perm (asking) sorts before api-refactor (working).
        let ask = s.iter().position(|l| l.contains("◆ needs-perm")).unwrap();
        let busy = s.iter().position(|l| l.contains("● api-refactor")).unwrap();
        assert!(ask < busy);
        assert!(
            s[ask + 1].contains("reply of needs-perm"),
            "two lines for an active session"
        );
        assert!(!text.contains("old-idle"), "quiet unnamed session folds");
        assert!(text.contains("+ 1 quiet"));
        assert!(text.contains("quiet = an unnamed session"));
        assert!(text.contains(" HOST-B"));
        assert!(s.last().unwrap().contains("space open/close"));
        // Gutter in the computer's colour on owned rows.
        assert!(s[ask].starts_with('▌'));
    }

    #[test]
    fn keys_open_fold_and_filter() {
        let mut st = state();
        assert_eq!(key(&mut st, KeyCode::Char(' '), 110), Action::None);
        let s = screen(&st, 110, 30).join("\n");
        assert!(
            s.contains("asked:   prompt of needs-perm"),
            "space opens the selected session:\n{s}"
        );
        assert!(s.contains("replied: reply of needs-perm"));
        key(&mut st, KeyCode::Char(' '), 110);
        assert!(
            !screen(&st, 110, 30).join("\n").contains("asked:"),
            "space closes it"
        );
        key(&mut st, KeyCode::Char('a'), 110);
        assert!(
            screen(&st, 110, 30).join("\n").contains("old-idle"),
            "a shows quiet sessions"
        );
        key(&mut st, KeyCode::Char('v'), 110);
        assert!(!screen(&st, 110, 30).join("\n").contains("SUMMARY"));
        key(&mut st, KeyCode::Char('m'), 110);
        let s = screen(&st, 110, 30).join("\n");
        assert!(s.contains("showing only host-a") && !s.contains("gadget-tests"));
        assert_eq!(
            key(&mut st, KeyCode::Char('o'), 110),
            Action::Focus("needs-perm".into())
        );
        assert_eq!(key(&mut st, KeyCode::Char('q'), 110), Action::Quit);
    }

    #[test]
    fn heading_stays_pinned_when_scrolled() {
        let mut st = state();
        for i in 0..30 {
            st.rows.push(row(
                "host-a",
                &format!("busy-{i:02}"),
                View::Busy,
                10 + i,
                false,
                "/srv/src/example.com/acme/widgets",
            ));
        }
        st.opts.show_summary = false;
        st.sel = 25;
        let s = screen(&st, 100, 14);
        assert!(
            s[2].contains("HOST-A"),
            "heading pinned on top of the body:\n{}",
            s.join("\n")
        );
    }
}
