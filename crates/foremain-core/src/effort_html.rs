//! The effort board as the HTML of the status page (design 50.5): the left
//! contents rail, the readout, one section per group with its verdict, and
//! one card per effort with its stage bar, rows, pull requests, bus posts and
//! links, then one section per linked service. The page's script only swaps this in and counts ages up; every
//! decision is made here.
//!
//! Ages are written as `<time data-at="<unix>">`; an element with
//! `data-open` turns stale in the page once its `data-at` is more than
//! [`STALE_AFTER_SECS`] old.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use sha2::{Digest as _, Sha256};

use crate::effort_board::{Board, Effort, Entry, STALE_AFTER_SECS, Status};
use crate::effort_links::{self, Link};

/// Links shown on a card for each service, so one with many items never
/// hides another's; the rest are in the service's section.
const LINKS_SHOWN: usize = 3;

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
/// was made, without each lane's last activity, which the page does not
/// show, and without a link's reason when that may carry an age or a load.
/// Two boards with equal digests render the same page, those aside, so a
/// busy lane alone never sends the page again.
pub fn digest(b: &Board) -> String {
    let mut b = b.clone();
    b.at = 0;
    for r in b
        .groups
        .iter_mut()
        .flat_map(|g| g.entries.iter_mut())
        .flat_map(|e| e.rows.iter_mut())
    {
        for l in &mut r.lanes {
            l.active = 0;
        }
        for l in r.links.iter_mut().filter(|l| !l.why_is_steady()) {
            l.why.clear();
        }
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
    links(&mut o, e);
    o.push_str("</article>");
    o
}

/// Where an item of a linked service is on the page.
fn item_anchor(l: &Link) -> String {
    anchor(&anchor("link", &l.service), &l.item)
}

/// A card's links, each to its item in the service's section.
fn links(o: &mut String, e: &Entry) {
    let mut all: Vec<&Link> = Vec::new();
    for l in e.rows.iter().flat_map(|r| &r.links) {
        if !all.contains(&l) {
            all.push(l);
        }
    }
    if all.is_empty() {
        return;
    }
    o.push_str(r#"<h4>Links</h4><ul class="links">"#);
    for service in effort_links::SERVICES {
        let of: Vec<&&Link> = all.iter().filter(|l| l.service == service).collect();
        for l in of.iter().take(LINKS_SHOWN) {
            let why = if l.why_is_steady() && !l.why.is_empty() {
                format!(": {}", esc(&l.why))
            } else {
                String::new()
            };
            let _ = write!(
                o,
                "<li>{} <a href=\"#{}\">{}</a> {}{why}</li>",
                esc(service),
                esc(&item_anchor(l)),
                esc(&l.item),
                esc(&l.says)
            );
        }
        if of.len() > LINKS_SHOWN {
            let _ = write!(
                o,
                "<li>{} <a href=\"#{}\">{} more</a></li>",
                esc(service),
                esc(&anchor("link", service)),
                of.len() - LINKS_SHOWN
            );
        }
    }
    o.push_str("</ul>");
}

/// What one service says of one item, and the cards of its efforts.
#[derive(Default)]
struct Item<'a> {
    said: Vec<&'a Link>,
    cards: Vec<(String, &'a str)>,
}

/// The items the efforts link to, by service in the order first linked.
fn items(b: &Board) -> Vec<(&str, BTreeMap<&str, Item<'_>>)> {
    let mut out: Vec<(&str, BTreeMap<&str, Item<'_>>)> = Vec::new();
    for service in effort_links::SERVICES {
        let mut of: BTreeMap<&str, Item<'_>> = BTreeMap::new();
        for g in &b.groups {
            for e in &g.entries {
                for r in &e.rows {
                    for l in r.links.iter().filter(|l| l.service == service) {
                        let i = of.entry(&l.item).or_default();
                        if !i.said.contains(&l) {
                            i.said.push(l);
                        }
                        let card = (anchor(&g.name, &e.name), r.row.id.as_str());
                        if !i.cards.contains(&card) {
                            i.cards.push(card);
                        }
                    }
                }
            }
        }
        if !of.is_empty() {
            out.push((service, of));
        }
    }
    out
}

/// One section per linked service: each item, what the service says of it,
/// the command that shows it, and the efforts it belongs to.
fn services(o: &mut String, now: i64, all: &[(&str, BTreeMap<&str, Item<'_>>)]) {
    for (service, items) in all {
        let _ = write!(
            o,
            r#"<section class="service" id="{}"><h2>{}</h2><table class="rows"><thead><tr><th>Item</th><th>Says</th><th>Why</th><th>Efforts</th><th>Shown by</th></tr></thead><tbody>"#,
            esc(&anchor("link", service)),
            esc(&title(service))
        );
        for (name, i) in items {
            let says: Vec<String> = i
                .said
                .iter()
                .map(|l| {
                    let when =
                        l.at.map_or_else(String::new, |t| format!(" {}", time(now, t, false)));
                    format!("{}{when}", esc(&l.says))
                })
                .collect();
            let why: Vec<String> = i
                .said
                .iter()
                .filter(|l| !l.why.is_empty())
                .map(|l| esc(&l.why))
                .collect();
            let mut open: Vec<&str> = i.said.iter().map(|l| l.open.as_str()).collect();
            open.dedup();
            let open: Vec<String> = open
                .iter()
                .map(|c| format!("<code>{}</code>", esc(c)))
                .collect();
            let cards: Vec<String> = i
                .cards
                .iter()
                .map(|(a, id)| format!("<a href=\"#{}\">{}</a>", esc(a), esc(id)))
                .collect();
            let _ = write!(
                o,
                "<tr id=\"{}\"><td class=\"item\">{}</td><td>{}</td><td class=\"title\">{}</td><td>{}</td><td>{}</td></tr>",
                esc(&item_anchor(i.said[0])),
                esc(name),
                says.join("<br>"),
                why.join("<br>"),
                cards.join(", "),
                open.join("<br>")
            );
        }
        o.push_str("</tbody></table></section>");
    }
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
    let linked = items(b);
    for (service, _) in &linked {
        let _ = write!(
            o,
            "<a class=\"group\" href=\"#{}\">{}</a>",
            esc(&anchor("link", service)),
            esc(&title(service))
        );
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
    services(&mut o, now, &linked);
    if !b.problems.is_empty() || !b.unread.is_empty() {
        o.push_str(r#"<section class="problems"><h2>Not read</h2><ul>"#);
        for p in b.problems.iter().chain(&b.unread) {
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
        "work graph" => "Work graph".into(),
        "zombie hunter" => "Zombie hunter".into(),
        "hunger" => "Hunger".into(),
        "placement" => "Placement".into(),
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
                session: String::new(),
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

    fn linked() -> Board {
        let mut b = sample();
        let link = |service: &str, item: &str, says: &str, why: &str| Link {
            service: service.into(),
            item: item.into(),
            says: says.into(),
            why: why.into(),
            at: None,
            open: "foremain x".into(),
        };
        let rows = &mut b.groups[0].entries[0].rows;
        rows[0].links = vec![
            link("work graph", "p/<n>", "on track", ""),
            link("zombie hunter", "s-1", "idle-unowned on m", "idle 3h"),
            link("hunger", "p/n", "waits", "no account has room"),
        ];
        rows[1].links = vec![link("work graph", "p/<n>", "on track", "")];
        b.unread = vec!["hunt & more".into()];
        b
    }

    #[test]
    fn every_link_on_a_card_lands_on_its_item_and_the_item_links_back() {
        let h = html(&linked());
        for a in ["link-work-graph-p--n-", "link-zombie-hunter-s-1"] {
            assert_eq!(h.matches(&format!("href=\"#{a}\"")).count(), 1, "{a}\n{h}");
            assert_eq!(h.matches(&format!("id=\"{a}\"")).count(), 1, "{a}\n{h}");
        }
        // One row for the item both rows of the effort name, with both.
        let back = "<a href=\"#focus-one---two\">A</a>, <a href=\"#focus-one---two\">B</a>";
        assert_eq!(h.matches(back).count(), 1, "{h}");
        assert!(h.contains("p/&lt;n&gt;") && !h.contains("p/<n>"));
        assert!(h.contains("<li>hunt &amp; more</li>"));
        // A board whose services were not read has no such section.
        assert!(!html(&sample()).contains("class=\"service\""));
    }

    #[test]
    fn a_card_shows_three_links_of_each_service_and_why_work_waits() {
        let mut b = linked();
        let links = &mut b.groups[0].entries[0].rows[0].links;
        for i in 0..4 {
            let mut l = links[0].clone();
            l.item = format!("p/{i}");
            links.insert(0, l);
        }
        let h = html(&b);
        let card = &h[h.find("<h4>Links</h4>").unwrap()..h.find("</article>").unwrap()];
        assert_eq!(card.matches("<li>work graph").count(), 4, "{card}");
        assert!(
            card.contains("<a href=\"#link-work-graph\">2 more</a>"),
            "{card}"
        );
        assert!(card.contains("zombie hunter <a"), "{card}");
        assert!(card.contains("waits: no account has room"), "{card}");
    }

    #[test]
    fn a_changed_age_in_a_reason_does_not_send_the_page_but_why_work_waits_does() {
        let a = linked();
        let why = |i: usize, w: &str| {
            let mut b = a.clone();
            b.groups[0].entries[0].rows[0].links[i].why = w.into();
            digest(&b)
        };
        assert_eq!(digest(&a), why(1, "idle 4h"));
        assert_ne!(digest(&a), why(2, "every allowed machine is full"));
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
