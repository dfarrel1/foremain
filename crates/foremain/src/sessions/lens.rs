//! `foremain lens` — universal terminal side-pane (`ratatui`) for ANY
//! harness (`claude-code`, `antigravity`, `gemini`, `codex`, `opencode`, `pi`,
//! `hermes`, Orca panes, etc.).
//!
//! Reads the harness-neutral session registry, open asks, and the per-session
//! redacted hook event streams under
//! `${XDG_STATE_HOME}/foremain/sessions/<harness>-<id>.events.jsonl`.
//!
//! Default mode is `watch` (zero model calls). Passing `--guide` (or pressing
//! `g` interactively) opts in to local Ollama narration (`$0/token`) over
//! loopback HTTP.

use std::fs;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::time::{Duration, Instant};

use foremain_core::ask::AskStatus;
use foremain_core::lens::{self, LensEvent, LensSnapshot};
use foremain_core::session::{SessionRecord, SessionState};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::layout::{Constraint, Direction, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, Paragraph, Wrap};

use super::asks;
use super::ctx::Ctx;

/// Default local Ollama endpoint.
pub const DEFAULT_OLLAMA_ADDR: &str = "127.0.0.1:11434";

/// Default local Ollama model used when `--guide` is enabled.
pub const DEFAULT_OLLAMA_MODEL: &str = "llama3.2";

/// Query options for `foremain lens`.
#[derive(Debug, Clone)]
pub struct Options {
    /// Filter events and sessions to one harness.
    pub harness: Option<String>,
    /// Filter events and sessions to one session ID (or prefix).
    pub session: Option<String>,
    /// Maximum recent events to show.
    pub limit: usize,
    /// Print once as plain text (no TUI).
    pub once: bool,
    /// Print once as JSON (no TUI).
    pub json: bool,
    /// Enable optional local Ollama step narration (default: false).
    pub guide: bool,
    /// Ollama `host:port` for `--guide`.
    pub ollama_addr: String,
    /// Ollama model name for `--guide`.
    pub ollama_model: String,
}

fn load_sessions(dir: &Path, opt: &Options) -> Vec<SessionRecord> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(text) = fs::read_to_string(&p) else {
            continue;
        };
        let Ok(rec) = serde_json::from_str::<SessionRecord>(&text) else {
            continue;
        };
        if rec.state == SessionState::Closed {
            continue;
        }
        if let Some(h) = &opt.harness
            && rec.harness != *h
        {
            continue;
        }
        if let Some(s) = &opt.session
            && !rec.session_id.starts_with(s.as_str())
        {
            continue;
        }
        out.push(rec);
    }
    out.sort_by(|a, b| b.last_activity.cmp(&a.last_activity));
    out
}

/// What has been read of one activity stream.
#[derive(Debug, Default)]
struct Stream {
    /// File identity: its inode on Unix (a rotation replaces the file).
    id: u64,
    /// Bytes read so far.
    offset: u64,
    /// A trailing line not yet ended by a newline.
    partial: Vec<u8>,
    /// The last events read, at most the view's limit.
    events: std::collections::VecDeque<LensEvent>,
}

/// The activity streams read so far, so a refresh reads only what was
/// appended since the last one. A stream that shrank or was replaced (log
/// rotation) is read again from the start.
#[derive(Debug, Default)]
pub struct EventCache {
    streams: std::collections::HashMap<std::path::PathBuf, Stream>,
}

#[cfg(unix)]
fn file_id(m: &fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    m.ino()
}

#[cfg(not(unix))]
fn file_id(_m: &fs::Metadata) -> u64 {
    0
}

impl EventCache {
    fn read(&mut self, p: &Path, limit: usize) {
        let Ok(meta) = fs::metadata(p) else {
            self.streams.remove(p);
            return;
        };
        let st = self.streams.entry(p.to_path_buf()).or_default();
        let id = file_id(&meta);
        if id != st.id || meta.len() < st.offset {
            *st = Stream {
                id,
                ..Stream::default()
            };
        }
        if meta.len() == st.offset {
            return;
        }
        let Ok(mut f) = fs::File::open(p) else {
            return;
        };
        let mut buf = std::mem::take(&mut st.partial);
        let had = buf.len();
        if io::Seek::seek(&mut f, io::SeekFrom::Start(st.offset)).is_err()
            || f.read_to_end(&mut buf).is_err()
        {
            buf.truncate(had);
            st.partial = buf;
            return;
        }
        st.offset += (buf.len() - had) as u64;
        let end = buf.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
        st.partial = buf.split_off(end);
        for ev in lens::parse_events(&String::from_utf8_lossy(&buf)) {
            st.events.push_back(ev);
            if st.events.len() > limit {
                st.events.pop_front();
            }
        }
    }
}

fn load_events(dir: &Path, opt: &Options, cache: &mut EventCache) -> Vec<LensEvent> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut seen = std::collections::HashSet::new();
    for entry in rd.flatten() {
        let p = entry.path();
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !name.ends_with(".events.jsonl") {
            continue;
        }
        cache.read(&p, opt.limit);
        seen.insert(p);
    }
    cache.streams.retain(|p, _| seen.contains(p));
    let mut events: Vec<LensEvent> = cache
        .streams
        .values()
        .flat_map(|s| s.events.iter())
        .filter(|ev| opt.harness.as_deref().is_none_or(|h| ev.harness == h))
        .filter(|ev| {
            opt.session
                .as_deref()
                .is_none_or(|s| ev.session_id.starts_with(s))
        })
        .cloned()
        .collect();
    events.sort_by_key(|a| a.ts);
    if events.len() > opt.limit {
        events.drain(..events.len() - opt.limit);
    }
    events
}

/// Gather a complete harness-neutral [`LensSnapshot`] from local state.
pub fn snapshot(ctx: &Ctx, opt: &Options) -> LensSnapshot {
    snapshot_with(ctx, opt, &mut EventCache::default())
}

/// [`snapshot`], reading the activity streams through `cache`.
pub fn snapshot_with(ctx: &Ctx, opt: &Options, cache: &mut EventCache) -> LensSnapshot {
    let sessions_dir = ctx.state.join("sessions");
    let sessions = load_sessions(&sessions_dir, opt);
    let events = load_events(&sessions_dir, opt, cache);
    let mut skipped = Vec::new();
    let lens_asks = ctx.claude().join("lens/asks");
    let mut open_asks: Vec<_> = asks::load_all(&ctx.asks(), &lens_asks, &mut skipped)
        .into_iter()
        .map(|l| l.ask)
        .filter(|a| a.status == AskStatus::Open)
        .filter(|a| opt.harness.as_deref().is_none_or(|h| a.harness == h))
        .filter(|a| {
            opt.session
                .as_deref()
                .is_none_or(|s| a.session_id.starts_with(s))
        })
        .collect();
    open_asks.sort_by(foremain_core::ask::queue_order);
    let narration = if opt.guide {
        Some(narrate_ollama(&opt.ollama_addr, &opt.ollama_model, &events))
    } else {
        None
    };
    LensSnapshot {
        now: ctx.now,
        sessions,
        open_asks,
        events,
        narration,
    }
}

/// Optional `$0/token` local Ollama narration over loopback HTTP/1.1.
/// Never panics; returns a clear status note when Ollama is offline.
pub fn narrate_ollama(addr: &str, model: &str, events: &[LensEvent]) -> String {
    if events.is_empty() {
        return "watch: waiting for hook activity".to_owned();
    }
    let recent: Vec<String> = events
        .iter()
        .rev()
        .take(8)
        .rev()
        .map(lens::format_event)
        .collect();
    let prompt = format!(
        "Summarize these coding-agent events in 2 concise sentences (what the agent is doing and whether any guard denied an action). Do not invent details:\n{}",
        recent.join("\n")
    );
    let body = serde_json::json!({
        "model": model,
        "prompt": prompt,
        "stream": false,
    })
    .to_string();
    let Ok(sock) = addr.parse::<SocketAddr>() else {
        return format!("guide: invalid Ollama address {addr} (expected host:port)");
    };
    let Ok(mut stream) = TcpStream::connect_timeout(&sock, Duration::from_secs(2)) else {
        return format!(
            "guide: Ollama not reachable at {addr} (run `ollama serve` for $0 local narration)"
        );
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    let req = format!(
        "POST /api/generate HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    if stream.write_all(req.as_bytes()).is_err() {
        return format!("guide: failed writing to Ollama at {addr}");
    }
    let mut raw = String::new();
    let _ = stream.read_to_string(&mut raw);
    let Some((_, json_part)) = raw.split_once("\r\n\r\n") else {
        return format!("guide: empty response from Ollama ({model})");
    };
    match serde_json::from_str::<serde_json::Value>(json_part) {
        Ok(v) => v["response"]
            .as_str()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                v["error"].as_str().map_or_else(
                    || format!("guide: model {model} returned no text"),
                    |e| format!("guide: {e}"),
                )
            }),
        Err(_) => format!("guide: non-JSON response from Ollama ({model})"),
    }
}

/// Run `foremain lens` in `--json`, `--once`, or interactive `ratatui` side-pane mode.
pub fn run(ctx: &Ctx, opt: &Options) -> Result<(), String> {
    if opt.json {
        let snap = snapshot(ctx, opt);
        println!("{}", serde_json::to_string(&snap).unwrap_or_default());
        return Ok(());
    }
    if opt.once {
        let snap = snapshot(ctx, opt);
        print!("{}", lens::render_text(&snap));
        return Ok(());
    }
    run_tui(opt)
}

fn run_tui(base_opt: &Options) -> Result<(), String> {
    enable_raw_mode().map_err(|e| format!("terminal raw mode: {e}"))?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen).map_err(|e| format!("alternate screen: {e}"))?;
    let backend = CrosstermBackend::new(stdout);
    let mut term = Terminal::new(backend).map_err(|e| format!("terminal init: {e}"))?;
    let res = tui_loop(&mut term, base_opt);
    let _ = disable_raw_mode();
    let _ = execute!(term.backend_mut(), LeaveAlternateScreen);
    let _ = term.show_cursor();
    res
}

fn tui_loop(
    term: &mut Terminal<CrosstermBackend<io::Stdout>>,
    base_opt: &Options,
) -> Result<(), String> {
    let mut opt = base_opt.clone();
    let mut guide = opt.guide;
    let mut scroll: usize = 0;
    let mut last_guide_ts: i64 = 0;
    let mut cached_narration: Option<String> = None;
    let mut last_refresh: Option<Instant> = None;
    let mut cache = EventCache::default();
    let mut accounts: Vec<String> = Vec::new();
    let mut graphs: Vec<String> = Vec::new();
    let mut snap = LensSnapshot {
        now: 0,
        sessions: Vec::new(),
        open_asks: Vec::new(),
        events: Vec::new(),
        narration: None,
    };

    loop {
        if last_refresh.is_none_or(|t| t.elapsed() >= Duration::from_millis(500)) {
            if let Ok(ctx) = Ctx::from_process() {
                opt.guide = false;
                snap = snapshot_with(&ctx, &opt, &mut cache);
                super::accounts::refresh_in_background(&ctx);
                accounts = super::accounts::read(&ctx)
                    .map_or_else(Vec::new, |c| super::accounts::lines(&c, ctx.now));
                accounts.extend(super::accounts::bus_lines(&ctx));
                graphs = crate::dag::lens_lines(&ctx);
                if guide {
                    let latest = snap.events.last().map_or(0, |e| e.ts);
                    if latest != last_guide_ts || cached_narration.is_none() {
                        last_guide_ts = latest;
                        cached_narration = Some(narrate_ollama(
                            &opt.ollama_addr,
                            &opt.ollama_model,
                            &snap.events,
                        ));
                    }
                    snap.narration.clone_from(&cached_narration);
                } else {
                    snap.narration = None;
                }
            }
            last_refresh = Some(Instant::now());
        }

        term.draw(|f| draw(f, &snap, &accounts, &graphs, guide, scroll))
            .map_err(|e| format!("draw: {e}"))?;

        if event::poll(Duration::from_millis(200)).map_err(|e| format!("poll: {e}"))?
            && let Event::Key(k) = event::read().map_err(|e| format!("read: {e}"))?
            && k.kind == KeyEventKind::Press
        {
            match k.code {
                KeyCode::Char('q') | KeyCode::Esc => break,
                KeyCode::Char('g') => {
                    guide = !guide;
                    if !guide {
                        cached_narration = None;
                    }
                    last_refresh = None;
                }
                KeyCode::Up | KeyCode::Char('k') => scroll = scroll.saturating_add(1),
                KeyCode::Down | KeyCode::Char('j') => scroll = scroll.saturating_sub(1),
                _ => {}
            }
        }
    }
    Ok(())
}

fn graph_widget(graphs: &[String]) -> Paragraph<'_> {
    let lines: Vec<Line> = graphs
        .iter()
        .take(6)
        .map(|g| {
            let color = if g.starts_with("  silent") {
                Color::Yellow
            } else {
                Color::Gray
            };
            Line::from(Span::styled(g.as_str(), Style::default().fg(color)))
        })
        .collect();
    Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title(" Work graph "))
}

fn sessions_widget<'a>(snap: &'a LensSnapshot, accounts: &'a [String]) -> Paragraph<'a> {
    let mut sess_lines: Vec<Line> = if snap.sessions.is_empty() {
        vec![Line::from("No active sessions in registry yet.")]
    } else {
        snap.sessions
            .iter()
            .take(3)
            .map(|s| {
                let short: String = s.session_id.chars().take(8).collect();
                let track = s.track.as_deref().unwrap_or("-");
                Line::from(vec![
                    Span::styled(
                        format!("{:<11} ", s.harness),
                        Style::default()
                            .fg(Color::Cyan)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(format!("{short} track={track}")),
                ])
            })
            .collect()
    };
    for a in accounts.iter().take(4) {
        let style = if a.starts_with("MAXED") || a.starts_with("WARN") {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default().add_modifier(Modifier::DIM)
        };
        sess_lines.push(Line::from(Span::styled(a.clone(), style)));
    }
    Paragraph::new(sess_lines).block(Block::default().borders(Borders::ALL).title(format!(
        " foremAIn lens ({} sessions) ",
        snap.sessions.len()
    )))
}

fn draw(
    f: &mut ratatui::Frame,
    snap: &LensSnapshot,
    accounts: &[String],
    graphs: &[String],
    guide: bool,
    scroll: usize,
) {
    let extra = u16::try_from(accounts.len().min(4)).unwrap_or(0);
    let mut constraints = vec![Constraint::Length(5 + extra), Constraint::Min(6)];
    if !snap.open_asks.is_empty() {
        constraints.insert(1, Constraint::Length(4));
    }
    if !graphs.is_empty() {
        let at = constraints.len() - 1;
        constraints.insert(
            at,
            Constraint::Length(u16::try_from(graphs.len().min(6)).unwrap_or(6) + 2),
        );
    }
    if guide {
        constraints.push(Constraint::Length(5));
    }
    constraints.push(Constraint::Length(1));

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints(constraints)
        .split(f.area());

    let mut idx = 0;
    f.render_widget(sessions_widget(snap, accounts), chunks[idx]);
    idx += 1;

    // Open asks (if any)
    if !snap.open_asks.is_empty() {
        let ask_lines: Vec<Line> = snap
            .open_asks
            .iter()
            .take(2)
            .map(|a| {
                Line::from(Span::styled(
                    format!("{} [{}] {}", a.id, a.harness, a.title),
                    Style::default().fg(Color::Yellow),
                ))
            })
            .collect();
        let asks_box = Paragraph::new(ask_lines).block(
            Block::default()
                .borders(Borders::ALL)
                .title(format!(" Needs you ({}) ", snap.open_asks.len())),
        );
        f.render_widget(asks_box, chunks[idx]);
        idx += 1;
    }

    // Work graphs (design 43): silent nodes and the critical path.
    if !graphs.is_empty() {
        f.render_widget(graph_widget(graphs), chunks[idx]);
        idx += 1;
    }

    // Activity stream (newest at bottom, scrollable upward)
    let end = snap.events.len().saturating_sub(scroll);
    let items: Vec<ListItem> = snap.events[..end]
        .iter()
        .rev()
        .take(30)
        .rev()
        .map(|ev| {
            let color = match ev.decision.as_str() {
                "deny" => Color::Red,
                "send-back" => Color::Yellow,
                "allow" => Color::Green,
                _ => Color::Gray,
            };
            ListItem::new(Line::from(Span::styled(
                lens::format_event(ev),
                Style::default().fg(color),
            )))
        })
        .collect();
    let feed = List::new(items).block(
        Block::default()
            .borders(Borders::ALL)
            .title(format!(" Activity ({}) ", snap.events.len())),
    );
    f.render_widget(feed, chunks[idx]);
    idx += 1;

    // Optional guide narration
    if guide {
        let text = snap
            .narration
            .as_deref()
            .unwrap_or("guide: waiting for events");
        let box_w = Paragraph::new(text).wrap(Wrap { trim: true }).block(
            Block::default()
                .borders(Borders::ALL)
                .title(" Guide (local Ollama) "),
        );
        f.render_widget(box_w, chunks[idx]);
        idx += 1;
    }

    // Footer
    let footer = Paragraph::new(format!(
        " q quit  ↑/↓ scroll  g guide:{} ",
        if guide { "ON" } else { "off" }
    ))
    .style(Style::default().fg(Color::DarkGray));
    f.render_widget(footer, chunks[idx]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(ts: i64, sid: &str) -> String {
        format!(
            "{{\"schema_version\":1,\"ts\":{ts},\"harness\":\"codex\",\"session_id\":\"{sid}\",\"kind\":\"tool.before\",\"decision\":\"allow\"}}\n"
        )
    }

    fn opts(limit: usize) -> Options {
        Options {
            harness: None,
            session: None,
            limit,
            once: true,
            json: false,
            guide: false,
            ollama_addr: String::new(),
            ollama_model: String::new(),
        }
    }

    fn append(p: &Path, s: &str) {
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(p)
            .unwrap()
            .write_all(s.as_bytes())
            .unwrap();
    }

    #[test]
    #[allow(clippy::many_single_char_names)]
    fn refreshes_read_only_what_was_appended() {
        let tmp = tempfile::tempdir().unwrap();
        let t = &tmp;
        let p = t.path().join("codex-a.events.jsonl");
        append(&p, &(line(1, "a") + &line(2, "a")));
        let mut cache = EventCache::default();
        let c = &mut cache;
        let o = opts(100);
        assert_eq!(load_events(t.path(), &o, c).len(), 2);
        let off = c.streams[&p].offset;

        // A half-written line waits for its newline.
        let next = line(3, "a");
        let (head, tail) = next.split_at(20);
        append(&p, head);
        assert_eq!(load_events(t.path(), &o, c).len(), 2);
        append(&p, tail);
        let ev = load_events(t.path(), &o, c);
        assert_eq!(ev.iter().map(|e| e.ts).collect::<Vec<_>>(), [1, 2, 3]);
        assert!(c.streams[&p].offset > off);

        // A rotation replaces the file: it is read again from the start.
        let q = t.path().join("new");
        fs::write(&q, line(2, "a") + &line(3, "a") + &line(4, "a")).unwrap();
        fs::rename(&q, &p).unwrap();
        let ev = load_events(t.path(), &o, c);
        assert_eq!(ev.iter().map(|e| e.ts).collect::<Vec<_>>(), [2, 3, 4]);

        // A removed stream drops out.
        fs::remove_file(&p).unwrap();
        assert_eq!(load_events(t.path(), &o, c).len(), 0);
        assert!(c.streams.is_empty());
    }

    #[test]
    fn the_limit_holds_per_stream_and_overall() {
        let t = tempfile::tempdir().unwrap();
        for sid in ["a", "b"] {
            let text: String = (0..10).map(|i| line(i, sid)).collect();
            fs::write(t.path().join(format!("codex-{sid}.events.jsonl")), text).unwrap();
        }
        let mut c = EventCache::default();
        let ev = load_events(t.path(), &opts(4), &mut c);
        assert_eq!(ev.len(), 4);
        assert!(ev.iter().all(|e| e.ts >= 8));
        assert!(c.streams.values().all(|s| s.events.len() <= 4));
    }
}
