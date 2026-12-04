//! `foremain bus watch`: a live, read-only view of the messages on the
//! buses (design 28), a `ratatui` front end over `foremain_core::bus_view`.
//!
//! Open requests (nobody acknowledged or answered them) stand at the top;
//! below, every message newest first, one aligned line each: time, bus,
//! kind, sender, recipient, text, and whether it was answered.

use std::collections::BTreeMap;
use std::time::Duration;

use anyhow::Result;
use foremain_bus::Env;
use foremain_bus::file::{Bus, Layout};
use foremain_core::bus::Event;
use foremain_core::bus_view::{self, Filter, Kind, Msg};
use foremain_core::session_view::{self, ago, clip};
use ratatui::Frame;
use ratatui::crossterm::event::{self, Event as TermEvent, KeyCode, KeyEventKind};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

/// At most this many bytes are read from the end of each bus file at start.
pub const START_BYTES: u64 = 4 << 20;
/// At most this many messages are kept, oldest dropped first.
pub const KEEP: usize = 20_000;

/// A bus named by a 12-character hex hash is one clone's own bus.
pub fn per_clone(name: &str) -> bool {
    name.len() == 12 && name.chars().all(|c| c.is_ascii_hexdigit())
}

/// The buses to watch: those named, else every bus with a file under
/// `${XDG_STATE_HOME}/agent-bus/buses/`, per-clone buses only with `all`.
pub fn buses(env: &Env, named: &[String], all: bool) -> Result<Vec<String>> {
    if !named.is_empty() {
        return Ok(named.to_vec());
    }
    let dir = env.state_dir()?.join("buses");
    let mut v: Vec<String> = std::fs::read_dir(&dir).map_or_else(
        |_| Vec::new(),
        |rd| {
            rd.flatten()
                .filter_map(|e| e.file_name().to_str().map(str::to_owned))
                .filter(|n| all || !per_clone(n))
                .collect()
        },
    );
    v.sort();
    Ok(v)
}

/// Reads every namespace of every watched bus, picking up where it left off.
pub struct Reader {
    buses: Vec<(String, Bus)>,
    offsets: BTreeMap<(String, String), u64>,
    events: Vec<(String, String, Event)>,
}

impl std::fmt::Debug for Reader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reader")
            .field(
                "buses",
                &self.buses.iter().map(|(n, _)| n).collect::<Vec<_>>(),
            )
            .field("events", &self.events.len())
            .finish_non_exhaustive()
    }
}

impl Reader {
    /// A reader over `names`.
    pub fn new(env: &Env, names: &[String]) -> Result<Reader> {
        let mut buses = Vec::new();
        for n in names {
            buses.push((n.clone(), Bus::new(Layout::new(env, n, false)?)));
        }
        Ok(Reader {
            buses,
            offsets: BTreeMap::new(),
            events: Vec::new(),
        })
    }

    /// Read what is new; true when anything was.
    pub fn poll(&mut self) -> bool {
        let mut any = false;
        for (name, bus) in &self.buses {
            for ns in bus.namespaces().unwrap_or_default() {
                let k = (name.clone(), ns.clone());
                let since = match self.offsets.get(&k) {
                    Some(o) => *o,
                    None => bus.size(&ns).unwrap_or(0).saturating_sub(START_BYTES),
                };
                let Ok((recs, end)) = bus.read(&ns, since) else {
                    continue;
                };
                self.offsets.insert(k, end);
                for r in recs {
                    any = true;
                    let id = r.effective_id();
                    self.events.push((name.clone(), id, r.event));
                }
            }
        }
        if self.events.len() > KEEP {
            let cut = self.events.len() - KEEP;
            self.events.drain(..cut);
        }
        any
    }

    /// The messages read so far.
    pub fn messages(&self) -> Vec<Msg> {
        bus_view::build(self.events.clone())
    }
}

/// Everything one frame shows.
#[derive(Debug, Clone, Default)]
pub struct WatchState {
    /// Every message, oldest first.
    pub msgs: Vec<Msg>,
    /// The buses watched.
    pub buses: Vec<String>,
    /// Filters.
    pub filter: Filter,
    /// Selected line among the selectable ones.
    pub sel: usize,
    /// Opened message, by bus and id.
    pub opened: Option<(String, String)>,
    /// Now, Unix seconds.
    pub now: i64,
    /// Each lane's link phrase and whether it is degraded
    /// (`crate::bus_status::short`), shown under the header.
    pub links: Vec<(String, bool)>,
}

impl WatchState {
    /// Messages that pass the filters: open requests first (oldest first),
    /// then every message newest first.
    pub fn shown(&self) -> (Vec<&Msg>, Vec<&Msg>) {
        let pass: Vec<&Msg> = self.msgs.iter().filter(|m| self.filter.passes(m)).collect();
        let open: Vec<&Msg> = pass
            .iter()
            .copied()
            .filter(|m| m.open_request(self.now))
            .collect();
        let all: Vec<&Msg> = pass.iter().rev().copied().take(2000).collect();
        (open, all)
    }

    fn selectable(&self) -> Vec<&Msg> {
        let (open, all) = self.shown();
        open.into_iter().chain(all).collect()
    }
}

/// What a key asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Keep going.
    None,
    /// Leave.
    Quit,
}

/// Apply one key.
pub fn key(st: &mut WatchState, code: KeyCode) -> Action {
    let sel = st.selectable();
    let n = sel.len();
    let cur = sel
        .get(st.sel.min(n.saturating_sub(1)))
        .map(|m| (*m).clone());
    match code {
        KeyCode::Char('q') | KeyCode::Esc => return Action::Quit,
        KeyCode::Down | KeyCode::Char('j') => st.sel = (st.sel + 1).min(n.saturating_sub(1)),
        KeyCode::Up => st.sel = st.sel.saturating_sub(1),
        KeyCode::PageDown => st.sel = (st.sel + 20).min(n.saturating_sub(1)),
        KeyCode::PageUp => st.sel = st.sel.saturating_sub(20),
        KeyCode::Home => st.sel = 0,
        KeyCode::Enter | KeyCode::Char(' ') => {
            if let Some(m) = cur {
                let k = (m.bus.clone(), m.id.clone());
                st.opened = if st.opened.as_ref() == Some(&k) {
                    None
                } else {
                    Some(k)
                };
            }
        }
        KeyCode::Char('k') => {
            st.filter.kind = match st.filter.kind {
                None => Some(Kind::Request),
                Some(k) => Kind::ALL.iter().skip_while(|x| **x != k).nth(1).copied(),
            };
            st.sel = 0;
        }
        KeyCode::Char('t') => st.filter.hide_status = !st.filter.hide_status,
        KeyCode::Char('m') => {
            st.filter.machine = bus_view::cycle(
                st.filter.machine.as_ref(),
                &bus_view::values(&st.msgs, |m| &m.machine),
            );
            st.sel = 0;
        }
        KeyCode::Char('p') => {
            st.filter.program = bus_view::cycle(
                st.filter.program.as_ref(),
                &bus_view::values(&st.msgs, |m| &m.program),
            );
            st.sel = 0;
        }
        KeyCode::Char('b') => {
            st.filter.bus = bus_view::cycle(st.filter.bus.as_ref(), &st.buses);
            st.sel = 0;
        }
        KeyCode::Char('s') => {
            st.filter.session = match (&st.filter.session, cur) {
                (None, Some(m)) if !m.session.is_empty() => Some(m.session.clone()),
                _ => None,
            };
            st.sel = 0;
        }
        _ => {}
    }
    Action::None
}

fn kind_style(k: Kind) -> Style {
    match k {
        Kind::Request => Style::new().fg(Color::Magenta).add_modifier(Modifier::BOLD),
        Kind::Decision => Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
        Kind::Status => Style::new().add_modifier(Modifier::DIM),
        Kind::Ack => Style::new().fg(Color::Green),
    }
}

fn pad(s: &str, w: usize) -> String {
    let c = clip(s, w);
    format!("{c}{}", " ".repeat(w.saturating_sub(c.chars().count())))
}

/// Column widths: time, bus, kind, from, to; the text takes the rest.
struct Cols {
    bus: usize,
    from: usize,
    to: usize,
    text: usize,
}

fn cols(msgs: &[&Msg], w: usize) -> Cols {
    let m = |f: &dyn Fn(&Msg) -> usize, cap: usize| {
        msgs.iter().map(|x| f(x)).max().unwrap_or(4).clamp(4, cap)
    };
    let bus = m(&|x| x.bus.chars().count(), 10);
    let from = m(&|x| x.from().chars().count(), 26);
    let to = m(&|x| x.to_text().chars().count(), 20);
    // 2 indent, 5 time, 2, bus, 2, 10 kind, from, 3 arrow, to, 2, text, 2, 12 state
    let fixed = 2 + 5 + 2 + bus + 2 + 10 + from + 3 + to + 2 + 2 + 12;
    Cols {
        bus,
        from,
        to,
        text: w.saturating_sub(fixed).max(12),
    }
}

fn msg_line(m: &Msg, c: &Cols, now: i64, selected: bool) -> Line<'static> {
    let time = m.ts.get(11..16).unwrap_or("").to_owned();
    let state = match m.kind {
        Kind::Request if m.answered_by.is_empty() => format!("open {}", ago(now, m.at)),
        Kind::Request => "✓ answered".into(),
        Kind::Decision if !m.answered_by.is_empty() => "✓ acked".into(),
        _ => String::new(),
    };
    let text = session_view::one_line(&m.text);
    let mut spans = vec![
        Span::raw("  "),
        Span::styled(time, Style::new().add_modifier(Modifier::DIM)),
        Span::raw("  "),
        Span::styled(pad(&m.bus, c.bus), Style::new().fg(Color::Blue)),
        Span::raw("  "),
        Span::styled(
            pad(&format!("{} {}", m.kind.mark(), m.kind.word()), 10),
            kind_style(m.kind),
        ),
        Span::styled(pad(&m.from(), c.from), Style::new().fg(Color::Yellow)),
        Span::styled(" → ", Style::new().add_modifier(Modifier::DIM)),
        Span::styled(pad(&m.to_text(), c.to), Style::new().fg(Color::Yellow)),
        Span::raw("  "),
        Span::styled(
            pad(&text, c.text),
            if m.kind == Kind::Status {
                Style::new().add_modifier(Modifier::DIM)
            } else {
                Style::new()
            },
        ),
        Span::raw("  "),
        Span::styled(
            state.clone(),
            if state.starts_with("open") {
                Style::new().fg(Color::Red).add_modifier(Modifier::BOLD)
            } else {
                Style::new().fg(Color::Green)
            },
        ),
    ];
    if m.level == "urgent" || m.level == "warn" {
        spans[5].style = spans[5].style.fg(Color::Red);
    }
    if selected {
        for s in &mut spans {
            s.style = s.style.add_modifier(Modifier::REVERSED);
        }
    }
    Line::from(spans)
}

fn detail(m: &Msg, msgs: &[Msg], w: usize) -> Vec<Line<'static>> {
    let dim = Style::new().add_modifier(Modifier::DIM);
    let mut out: Vec<Line> = session_view::wrap(&m.text, w.saturating_sub(12))
        .into_iter()
        .take(12)
        .map(|l| Line::from(format!("        {l}")))
        .collect();
    let mut facts = format!(
        "        {} · {} · topic {} · {} · {}",
        m.id,
        m.ts,
        if m.topic.is_empty() {
            "update"
        } else {
            &m.topic
        },
        m.ns,
        if m.program.is_empty() {
            "?"
        } else {
            &m.program
        }
    );
    if !m.session.is_empty() {
        facts.push_str(&format!(" · session {}", m.session));
    }
    if !m.ref_id.is_empty() {
        facts.push_str(&format!(" · answers {}", m.ref_id));
    }
    out.push(Line::styled(clip(&facts, w).to_owned(), dim));
    for id in &m.answered_by {
        if let Some(a) = msgs.iter().find(|x| &x.id == id && x.bus == m.bus) {
            out.push(Line::styled(
                clip(
                    &format!(
                        "        ✓ {} {} {}",
                        a.ts.get(11..16).unwrap_or(""),
                        a.from(),
                        session_view::one_line(&a.text)
                    ),
                    w,
                )
                .to_owned(),
                Style::new().fg(Color::Green),
            ));
        }
    }
    out
}

/// Render one frame.
#[allow(clippy::too_many_lines, clippy::many_single_char_names)]
pub fn render(f: &mut Frame, st: &WatchState) {
    let area = f.area();
    let w = area.width as usize;
    let h = area.height as usize;
    let bold = Modifier::BOLD;
    let dim = Style::new().add_modifier(Modifier::DIM);
    let (open, all) = st.shown();
    let (by, n_open) = bus_view::tally(&st.msgs.iter().collect::<Vec<_>>(), st.now);
    let clock = foremain_core::session::rfc3339(st.now);
    let mut head = vec![
        Span::styled(
            format!(
                " foremain bus watch  {} UTC   ",
                clock.get(11..19).unwrap_or("")
            ),
            Style::new().add_modifier(bold),
        ),
        Span::styled(
            format!("{n_open} open requests   "),
            if n_open > 0 {
                Style::new().fg(Color::Red).add_modifier(bold)
            } else {
                dim
            },
        ),
    ];
    for k in Kind::ALL {
        head.push(Span::styled(
            format!(
                "{} {} {}  ",
                k.mark(),
                by.get(&k).copied().unwrap_or(0),
                k.plural()
            ),
            kind_style(k),
        ));
    }
    let mut link_spans = vec![Span::styled(" link ", dim)];
    if st.links.is_empty() {
        link_spans.push(Span::styled("no health from abusd here", dim));
    }
    for (text, degraded) in &st.links {
        link_spans.push(if *degraded {
            Span::styled(
                format!("{text}   "),
                Style::new().fg(Color::Red).add_modifier(bold),
            )
        } else {
            Span::styled(format!("{text}   "), dim)
        });
    }
    let mut out = vec![
        Line::from(head),
        Line::from(link_spans),
        Line::from(vec![
            Span::styled(format!(" buses {}", st.buses.join(", ")), dim),
            Span::styled(
                format!("   showing {}", st.filter.describe()),
                Style::new().fg(Color::Yellow),
            ),
        ]),
    ];
    let c = cols(
        &open.iter().chain(all.iter()).copied().collect::<Vec<_>>(),
        w,
    );
    let mut body: Vec<Line> = Vec::new();
    let mut sel_line = 0;
    let mut i = 0;
    let mut push = |body: &mut Vec<Line<'static>>, m: &Msg, i: &mut usize| {
        let selected = *i == st.sel;
        if selected {
            sel_line = body.len();
        }
        body.push(msg_line(m, &c, st.now, selected));
        if st.opened.as_ref() == Some(&(m.bus.clone(), m.id.clone())) {
            body.extend(detail(m, &st.msgs, w));
        }
        *i += 1;
    };
    body.push(Line::from(""));
    body.push(Line::from(vec![
        Span::styled(
            " ▶ OPEN REQUESTS",
            Style::new().fg(Color::Red).add_modifier(bold),
        ),
        Span::styled(
            format!(
                "  {}   last 24 h, nobody has acknowledged or answered them",
                open.len()
            ),
            dim,
        ),
    ]));
    for m in &open {
        push(&mut body, m, &mut i);
    }
    if open.is_empty() {
        body.push(Line::styled("    none", dim));
    }
    body.push(Line::from(""));
    body.push(Line::from(vec![
        Span::styled(" MESSAGES", Style::new().add_modifier(bold)),
        Span::styled("  newest first", dim),
    ]));
    for m in &all {
        push(&mut body, m, &mut i);
    }
    let room = h.saturating_sub(4);
    let top = sel_line
        .saturating_sub(room / 3)
        .min(body.len().saturating_sub(room));
    out.extend(body.into_iter().skip(top).take(room));
    while out.len() < h.saturating_sub(1) {
        out.push(Line::from(""));
    }
    out.truncate(h.saturating_sub(1));
    let foot = " ↑↓ select   enter details   k kind   t status   m computer   p program   s session   b bus   q quit";
    out.push(Line::styled(
        format!("{foot:<w$}"),
        Style::new().add_modifier(Modifier::REVERSED),
    ));
    f.render_widget(Paragraph::new(out), area);
}

/// One frame as plain text.
pub fn once_text(st: &WatchState, width: u16, height: u16) -> String {
    let Ok(mut t) = ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height));
    let Ok(_) = t.draw(|f| render(f, st));
    let buf = t.backend().buffer().clone();
    (0..height)
        .map(|y| {
            (0..width)
                .map(|x| buf[(x, y)].symbol().to_owned())
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim_end()
        .to_owned()
}

/// Options from the command line.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Buses named with `--bus`.
    pub buses: Vec<String>,
    /// Include per-clone buses.
    pub all: bool,
    /// Starting filters.
    pub filter: Filter,
    /// Print one frame and exit.
    pub once: bool,
    /// Its width.
    pub width: u16,
}

/// Run the watch until the person quits.
pub fn run(env: &Env, o: &Options) -> Result<()> {
    let names = buses(env, &o.buses, o.all)?;
    let mut reader = Reader::new(env, &names)?;
    reader.poll();
    let mut st = WatchState {
        msgs: reader.messages(),
        buses: names,
        filter: o.filter.clone(),
        now: unix_now(),
        links: crate::bus_status::shorts(env, unix_now()),
        ..WatchState::default()
    };
    if o.once {
        println!("{}", once_text(&st, o.width.max(60), 60));
        return Ok(());
    }
    let mut terminal = ratatui::init();
    let result = (|| -> Result<()> {
        loop {
            if reader.poll() {
                st.msgs = reader.messages();
            }
            st.now = unix_now();
            st.links = crate::bus_status::shorts(env, st.now);
            terminal.draw(|f| render(f, &st))?;
            if event::poll(Duration::from_secs(2))?
                && let TermEvent::Key(k) = event::read()?
                && k.kind == KeyEventKind::Press
                && key(&mut st, k.code) == Action::Quit
            {
                return Ok(());
            }
        }
    })();
    ratatui::restore();
    result
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIX: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/bus-watch");

    /// The recorded bus file, read the way the watch reads a real one.
    fn state() -> WatchState {
        let d = tempfile::tempdir().unwrap();
        let buses = d.path().join("agent-bus/buses/team");
        std::fs::create_dir_all(&buses).unwrap();
        std::fs::copy(
            format!("{FIX}/team/internal.jsonl"),
            buses.join("internal.jsonl"),
        )
        .unwrap();
        std::fs::create_dir_all(d.path().join("agent-bus/buses/0123456789ab")).unwrap();
        let env = Env::from_pairs([
            ("XDG_STATE_HOME", d.path().to_str().unwrap()),
            ("HOME", d.path().to_str().unwrap()),
        ]);
        let names = buses_of(&env);
        assert_eq!(names, ["team"], "per-clone buses only with --all");
        let mut r = Reader::new(&env, &names).unwrap();
        assert!(r.poll());
        assert!(!r.poll(), "nothing new on a second read");
        WatchState {
            msgs: r.messages(),
            buses: names,
            now: foremain_core::time::parse_utc_seconds("2027-01-15T10:00:00Z").unwrap(),
            ..WatchState::default()
        }
    }

    #[test]
    fn a_degraded_link_shows_in_the_header() {
        let mut st = state();
        st.links = vec![(
            "team: to host-b NOT ARRIVING 18m; repair redial 2m ago".into(),
            true,
        )];
        let screen = once_text(&st, 120, 12);
        assert!(
            screen.contains("link team: to host-b NOT ARRIVING 18m; repair redial 2m ago"),
            "{screen}"
        );
    }

    fn buses_of(env: &Env) -> Vec<String> {
        buses(env, &[], false).unwrap()
    }

    fn screen(st: &WatchState) -> Vec<String> {
        once_text(st, 160, 40).lines().map(str::to_owned).collect()
    }

    #[test]
    fn open_requests_stand_at_the_top() {
        let st = state();
        let s = screen(&st);
        let text = s.join("\n");
        assert!(s[0].contains("2 open requests"), "{}", s[0]);
        assert!(
            s[0].contains("▶ 4 requests")
                && s[0].contains("◆ 1 decisions")
                && s[0].contains("✓ 1 acks"),
            "{}",
            s[0]
        );
        let open = s
            .iter()
            .position(|l| l.contains("▶ OPEN REQUESTS"))
            .unwrap();
        let all = s.iter().position(|l| l.contains(" MESSAGES")).unwrap();
        let pinned: Vec<&String> = s[open + 1..all - 1].iter().collect();
        assert_eq!(pinned.len(), 2, "{text}");
        assert!(pinned[0].contains("for the operator") && pinned[0].contains("→ everyone"));
        // The lead was replaced: the ask moved to its successor, still open.
        assert!(
            pinned[1].contains("may I take code GB-12")
                && pinned[1].contains("→ session eeeeeeee")
                && pinned[1].contains("open 7m"),
            "{text}"
        );
        // A requeue line is status, and the ask the lead answered by naming
        // its PR is closed: neither shows an age.
        let requeue = s.iter().find(|l| l.contains("REQUEUE #412")).unwrap();
        assert!(
            requeue.contains("· status") && !requeue.contains("open "),
            "{requeue}"
        );
        let go = s.iter().find(|l| l.contains("waiting on your GO")).unwrap();
        assert!(go.contains("✓ answered") && !go.contains("open "), "{go}");
        // The acknowledged request shows as answered in the stream.
        let asked = s
            .iter()
            .find(|l| l.contains("run the integration suite"))
            .unwrap();
        assert!(
            asked.contains("✓ answered")
                && asked.contains("laptop · parser")
                && asked.contains("→ session bbbbbbbb"),
            "{asked}"
        );
        // Newest first below; the TO prefix moves into the recipient column.
        let first = s[all + 1].clone();
        assert!(first.contains("replaces cccccccc"), "{first}");
        assert!(!text.contains("TO session"), "{text}");
        assert!(text.contains("◆ decision") && text.contains("keep the version 1 schema"));
    }

    #[test]
    fn filters_and_details() {
        let mut st = state();
        key(&mut st, KeyCode::Char('t'));
        assert!(
            !screen(&st).join("\n").contains("suite 3 of 5 green"),
            "t hides status"
        );
        key(&mut st, KeyCode::Char('t'));
        key(&mut st, KeyCode::Char('k'));
        let s = screen(&st).join("\n");
        assert!(
            s.contains("showing requests") && !s.contains("keep the version 1 schema"),
            "{s}"
        );
        key(&mut st, KeyCode::Char('k'));
        assert!(screen(&st).join("\n").contains("showing decisions"));
        for _ in 0..3 {
            key(&mut st, KeyCode::Char('k'));
        }
        assert_eq!(st.filter.kind, None, "k cycles back to every kind");
        key(&mut st, KeyCode::Char('m'));
        assert_eq!(st.filter.machine.as_deref(), Some("buildbox"));
        key(&mut st, KeyCode::Char('m'));
        key(&mut st, KeyCode::Char('m'));
        key(&mut st, KeyCode::Char('m'));
        assert_eq!(st.filter.machine, None);
        key(&mut st, KeyCode::Char('p'));
        assert_eq!(st.filter.program.as_deref(), Some("claude-code"));
        key(&mut st, KeyCode::Char('p'));
        key(&mut st, KeyCode::Char('p'));
        // s narrows to the selected message's session, again clears it.
        st.sel = 0;
        key(&mut st, KeyCode::Char('s'));
        assert_eq!(
            st.filter.session.as_deref(),
            Some("aaaaaaaa-1111-4111-8111-111111111111")
        );
        key(&mut st, KeyCode::Char('s'));
        assert_eq!(st.filter.session, None);
        // Enter opens the selected message: its ids, and what answered it.
        let idx = st
            .selectable()
            .iter()
            .position(|m| m.text.contains("integration suite"))
            .unwrap();
        st.sel = idx;
        key(&mut st, KeyCode::Enter);
        let s = screen(&st).join("\n");
        assert!(
            s.contains("01KA0000000000000000000002") && s.contains("✓ 09:06 buildbox · bbbbbbbb"),
            "{s}"
        );
        assert_eq!(key(&mut st, KeyCode::Char('q')), Action::Quit);
    }
}
