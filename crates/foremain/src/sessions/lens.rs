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

fn load_events(dir: &Path, opt: &Options) -> Vec<LensEvent> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut events = Vec::new();
    for entry in rd.flatten() {
        let p = entry.path();
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !name.ends_with(".events.jsonl") {
            continue;
        }
        let Ok(text) = fs::read_to_string(&p) else {
            continue;
        };
        for ev in lens::parse_events(&text) {
            if let Some(h) = &opt.harness
                && ev.harness != *h
            {
                continue;
            }
            if let Some(s) = &opt.session
                && !ev.session_id.starts_with(s.as_str())
            {
                continue;
            }
            events.push(ev);
        }
    }
    events.sort_by_key(|a| a.ts);
    if events.len() > opt.limit {
        events.drain(..events.len() - opt.limit);
    }
    events
}

/// Gather a complete harness-neutral [`LensSnapshot`] from local state.
pub fn snapshot(ctx: &Ctx, opt: &Options) -> LensSnapshot {
    let sessions_dir = ctx.state.join("sessions");
    let sessions = load_sessions(&sessions_dir, opt);
    let events = load_events(&sessions_dir, opt);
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
                snap = snapshot(&ctx, &opt);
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

        term.draw(|f| draw(f, &snap, guide, scroll))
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

fn sessions_widget(snap: &LensSnapshot) -> Paragraph<'_> {
    let sess_lines: Vec<Line> = if snap.sessions.is_empty() {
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
    Paragraph::new(sess_lines).block(Block::default().borders(Borders::ALL).title(format!(
        " foremAIn lens ({} sessions) ",
        snap.sessions.len()
    )))
}

fn draw(f: &mut ratatui::Frame, snap: &LensSnapshot, guide: bool, scroll: usize) {
    let mut constraints = vec![Constraint::Length(5), Constraint::Min(6)];
    if !snap.open_asks.is_empty() {
        constraints.insert(1, Constraint::Length(4));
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
    f.render_widget(sessions_widget(snap), chunks[idx]);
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
