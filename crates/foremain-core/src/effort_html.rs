//! The effort board as the HTML of the status page (design 50.5): the left
//! contents rail, the readout, one section per group with its verdict, and
//! one card per effort with its stage bar, rows, pull requests and bus
//! posts. The page's script only swaps this in and counts ages up; every
//! decision is made here.
//!
//! Ages are written as `<time data-at="<unix>">`; an element with
//! `data-open` turns stale in the page once its `data-at` is more than
//! [`STALE_AFTER_SECS`] old.

use std::fmt::Write as _;

use sha2::{Digest as _, Sha256};

use crate::effort_board::{Board, Effort, Entry, STALE_AFTER_SECS, Status};

/// Text escaped for HTML content and attribute values.
pub fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            c => o.push(c),
        }
    }
    o
}

/// A short, stable id for an anchor.
fn anchor(group: &str, name: &str) -> String {
    let mut s = String::from(group);
    s.push('-');
    for c in name.chars() {
        s.push(if c.is_ascii_alphanumeric() {
            c.to_ascii_lowercase()
        } else {
            '-'
        });
    }
    s
}

/// What changes when the page changes: the board's JSON without the time it
/// was made and without each lane's last activity, which the page does not
/// show. Two boards with equal digests render the same page, ages aside, so
/// a busy lane alone never sends the page again.
pub fn digest(b: &Board) -> String {
    let mut b = b.clone();
    b.at = 0;
    for l in b
        .groups
        .iter_mut()
        .flat_map(|g| g.entries.iter_mut())
        .flat_map(|e| e.rows.iter_mut())
        .flat_map(|r| r.lanes.iter_mut())
    {
        l.active = 0;
    }
    let j = serde_json::to_vec(&b).unwrap_or_default();
    hex(&Sha256::digest(&j)[..8])
}

fn hex(b: &[u8]) -> String {
    b.iter().fold(String::new(), |mut s, x| {
        let _ = write!(s, "{x:02x}");
        s
    })
}

fn age(now: i64, at: i64) -> String {
    let s = (now - at).max(0);
    if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m", s / 60)
    } else if s < 86_400 {
        format!("{}h{:02}", s / 3600, (s % 3600) / 60)
    } else {
        format!("{}d{}h", s / 86_400, (s % 86_400) / 3600)
    }
}

/// `<time>` for a moment, counting up in the page.
fn time(now: i64, at: i64, open: bool) -> String {
    let stale = open && now - at > STALE_AFTER_SECS;
    format!(
        r#"<time data-at="{at}"{}{}>{} ago</time>"#,
        if open { " data-open" } else { "" },
        if stale { r#" class="stale""# } else { "" },
        age(now, at)
    )
}

fn pill(s: Status) -> String {
    format!(r#"<span class="pill {w}">{w}</span>"#, w = s.word())
}

fn counts<'a>(rows: impl Iterator<Item = &'a Effort>) -> [usize; 4] {
    let mut c = [0; 4];
    for e in rows {
        c[e.status as usize] += 1;
    }
    c
}

/// One line saying where a group stands.
fn verdict(entries: &[Entry]) -> String {
    let mut c = [0usize; 4];
    let mut stale = 0;
    for e in entries {
        c[e.status as usize] += 1;
        if e.stale && matches!(e.status, Status::Active | Status::Queued) {
            stale += 1;
        }
    }
    let mut parts = Vec::new();
    for (i, w) in ["active", "queued", "held", "complete"].iter().enumerate() {
        if c[i] > 0 {
            parts.push(format!("{} {w}", c[i]));
        }
    }
    if stale > 0 {
        parts.push(format!("{stale} not moved for an hour"));
    }
    parts.join(" · ")
}

fn stage_bar(e: &Entry) -> String {
    let total = e.rows.len().max(1);
    let done = e
        .rows
        .iter()
        .filter(|r| r.status == Status::Complete)
        .count();
    let mut o =
        format!(r#"<div class="stage" role="img" aria-label="{done} of {total} rows complete">"#);
    for r in &e.rows {
        let _ = write!(
            o,
            r#"<i class="{}" title="{}: {}"></i>"#,
            r.status.word(),
            esc(&r.row.id),
            r.status.word()
        );
    }
    let _ = write!(
        o,
        r#"</div><span class="mute">{done}/{total} complete</span>"#
    );
    o
}

fn moved(now: i64, e: &Entry) -> String {
    let open = matches!(e.status, Status::Active | Status::Queued);
    match &e.moved {
        Some(m) => format!(
            r#"last moved {} <span class="mute">({})</span>"#,
            time(now, m.at, open),
            esc(&m.by)
        ),
        None if open => r#"<span class="stale">never moved</span>"#.to_owned(),
        None => r#"<span class="mute">never moved</span>"#.to_owned(),
    }
}

fn card(now: i64, group: &str, e: &Entry) -> String {
    let mut o = format!(
        r#"<article class="card {}" id="{}"><header><h3>{}</h3>{}</header>"#,
        e.status.word(),
        esc(&anchor(group, &e.name)),
        esc(&e.name),
        pill(e.status)
    );
    let _ = write!(o, r#"<div class="bar">{}</div>"#, stage_bar(e));
    let _ = write!(o, r#"<p class="moved">{}</p>"#, moved(now, e));
    if !e.missing.is_empty() {
        let _ = write!(
            o,
            r#"<p class="warn">Not in the efforts file: {}</p>"#,
            esc(&e.missing.join(", "))
        );
    }
    o.push_str(r#"<table class="rows"><thead><tr><th>Row</th><th>Status</th><th>Owner lane</th><th>Last moved</th><th>Title</th></tr></thead><tbody>"#);
    for r in &e.rows {
        let lane = match r.lanes.first() {
            Some(l) => format!(
                "{} <span class=\"mute\">{} on {}</span>",
                esc(&r.row.owner),
                esc(&l.state),
                esc(&l.machine)
            ),
            None => format!(
                "{} <span class=\"mute\">no session</span>",
                esc(&r.row.owner)
            ),
        };
        let open = matches!(r.status, Status::Active | Status::Queued);
        let when = r.moved.as_ref().map_or_else(
            || "never".to_owned(),
            |m| {
                format!(
                    "{} <span class=\"mute\">{}</span>",
                    time(now, m.at, open),
                    esc(&m.by)
                )
            },
        );
        let _ = write!(
            o,
            "<tr><td>{}</td><td>{}</td><td>{lane}</td><td>{when}</td><td class=\"title\">{}</td></tr>",
            esc(&r.row.id),
            pill(r.status),
            esc(&r.row.title)
        );
    }
    o.push_str("</tbody></table>");
    let prs: Vec<_> = e.rows.iter().flat_map(|r| r.prs.iter()).collect();
    if !prs.is_empty() {
        o.push_str(r#"<h4>Pull requests</h4><ul class="prs">"#);
        for p in prs.iter().take(8) {
            let _ = write!(
                o,
                r#"<li><a href="{}" rel="noreferrer">{}#{}</a> <span class="pill {}">{}</span> <span class="checks {}">{}</span> {} {}</li>"#,
                esc(&p.url),
                esc(&p.repo),
                p.number,
                esc(&p.state),
                esc(&p.state),
                esc(&p.checks.replace(' ', "-")),
                esc(&p.checks),
                esc(&p.title),
                time(now, p.updated, false)
            );
        }
        o.push_str("</ul>");
    }
    let mut posts: Vec<_> = e.rows.iter().flat_map(|r| r.posts.iter()).collect();
    posts.sort_by_key(|p| std::cmp::Reverse(p.at));
    posts.dedup_by(|a, b| a.id == b.id);
    if !posts.is_empty() {
        o.push_str(r#"<h4>Bus</h4><ul class="posts">"#);
        for p in posts.iter().take(5) {
            let text: String = p.text.chars().take(280).collect();
            let more = if p.text.chars().count() > 280 {
                "…"
            } else {
                ""
            };
            let _ = write!(
                o,
                r#"<li>{} <span class="mute">{} {}</span> {}{more}</li>"#,
                time(now, p.at, false),
                esc(&p.track),
                esc(&p.id),
                esc(&text)
            );
        }
        o.push_str("</ul>");
    }
    o.push_str("</article>");
    o
}

/// The page body: the rail, the readout and the groups.
pub fn html(b: &Board) -> String {
    let now = b.at;
    let all: Vec<&Effort> = b
        .groups
        .iter()
        .flat_map(|g| g.entries.iter().flat_map(|e| e.rows.iter()))
        .collect();
    let c = counts(all.iter().copied());
    let mut o = String::from(r#"<nav class="rail" aria-label="Contents">"#);
    for g in &b.groups {
        let _ = write!(
            o,
            "<a class=\"group\" href=\"#{}\">{}</a>",
            esc(&g.name),
            esc(&title(&g.name))
        );
        for e in &g.entries {
            let _ = write!(
                o,
                "<a class=\"item {}\" href=\"#{}\">{}</a>",
                e.status.word(),
                esc(&anchor(&g.name, &e.name)),
                esc(&e.name)
            );
        }
    }
    o.push_str("</nav><div class=\"main\">");
    let _ = write!(
        o,
        r#"<section class="readout"><div class="big">{}<small> of {} rows active</small></div><div class="cells">"#,
        c[Status::Active as usize],
        all.len()
    );
    for e in &all {
        let _ = write!(
            o,
            r#"<i class="{}" title="{}: {}"></i>"#,
            e.status.word(),
            esc(&e.row.id),
            e.status.word()
        );
    }
    let _ = write!(
        o,
        r#"</div><p class="mute">{} active · {} queued · {} held · {} complete · made {}</p></section>"#,
        c[0],
        c[1],
        c[2],
        c[3],
        time(now, now, false)
    );
    for g in &b.groups {
        let _ = write!(
            o,
            r#"<section class="group" id="{}"><h2>{}</h2><p class="verdict">{}</p>"#,
            esc(&g.name),
            esc(&title(&g.name)),
            esc(&verdict(&g.entries))
        );
        for e in &g.entries {
            o.push_str(&card(now, &g.name, e));
        }
        o.push_str("</section>");
    }
    if !b.problems.is_empty() {
        o.push_str(r#"<section class="problems"><h2>Not read</h2><ul>"#);
        for p in &b.problems {
            let _ = write!(o, "<li>{}</li>", esc(p));
        }
        o.push_str("</ul></section>");
    }
    o.push_str("</div>");
    o
}

fn title(group: &str) -> String {
    match group {
        "focus" => "Focus".into(),
        "open" => "Open".into(),
        "parked" => "Parked".into(),
        "complete" => "Complete".into(),
        g => g.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effort_board::{Evidence, Focus, Lane, Post, board, parse};

    fn sample() -> Board {
        let (rows, problems) =
            parse("A\tw\topen\t<b>first</b>\talpha\nB\tw\tclosed\tsecond\t\nC\tw\theld\tthird\t\n");
        let ev = Evidence {
            posts: vec![Post {
                id: "m1".into(),
                bus: "b".into(),
                at: 10_000 - 4000,
                track: "w".into(),
                text: "alpha <script>".into(),
            }],
            lanes: vec![Lane {
                name: "w".into(),
                machine: "m".into(),
                session: "s".into(),
                state: "idle".into(),
                waits_on: None,
                active: 9_000,
            }],
            ..Evidence::default()
        };
        let focus = vec![Focus {
            name: "One & two".into(),
            rows: vec!["A".into(), "B".into()],
        }];
        board(&rows, problems, &focus, &ev, 10_000)
    }

    #[test]
    fn text_from_the_file_and_the_bus_is_escaped() {
        let h = html(&sample());
        assert!(!h.contains("<b>first") && h.contains("&lt;b&gt;first"));
        assert!(!h.contains("<script>") && h.contains("alpha &lt;script&gt;"));
        assert!(h.contains("One &amp; two"));
    }

    #[test]
    fn groups_rail_and_stale_ages_are_rendered() {
        let h = html(&sample());
        let focus = h.find(r#"id="focus""#).unwrap();
        let parked = h.find(r#"id="parked""#).unwrap();
        assert!(focus < parked);
        assert!(h.contains(r##"href="#focus-one---two""##));
        // A moved an hour and more ago, open: stale in the page.
        assert!(
            h.contains(r#"data-at="6000" data-open class="stale""#),
            "{h}"
        );
        assert!(h.contains("1/2 complete"));
        assert!(h.contains("1 not moved for an hour"));
    }

    #[test]
    fn the_digest_ignores_the_time_and_lane_activity_the_page_does_not_show() {
        let a = sample();
        let mut b = a.clone();
        b.at += 50;
        assert_eq!(digest(&a), digest(&b));
        let lane = b
            .groups
            .iter_mut()
            .flat_map(|g| g.entries.iter_mut())
            .flat_map(|e| e.rows.iter_mut())
            .flat_map(|r| r.lanes.iter_mut())
            .next()
            .expect("the sample has a lane");
        lane.active += 50;
        assert_eq!(digest(&a), digest(&b), "a lane's activity is not shown");
        b.groups.pop();
        assert_ne!(digest(&a), digest(&b));
    }
}
