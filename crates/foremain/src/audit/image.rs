//! The share image (design 35.9): the receipt drawn as SVG from its numbers
//! and rendered to PNG in-process with the two fonts compiled in, so nothing
//! is fetched and no installed font is used. It carries only what the
//! terminal receipt carries.

#![allow(clippy::many_single_char_names, clippy::too_many_lines)]

use std::sync::Arc;

use resvg::{tiny_skia, usvg};

use super::persona::{count, duration, money};
use super::render::{Line, Receipt, span_text, wrap};

const REGULAR: &[u8] = include_bytes!("../../assets/fonts/JetBrainsMonoNL-Regular.ttf");
const BOLD: &[u8] = include_bytes!("../../assets/fonts/JetBrainsMonoNL-ExtraBold.ttf");
const FAMILY: &str = "JetBrains Mono NL";
/// Advance of one character, as a share of the font size.
const ADVANCE: f64 = 0.6;

/// The command every image ends with.
pub const COMMAND: &str = "npx foremain audit";

const NIGHT: &str = "#16130f";
const PAPER: &str = "#f7f3ea";
const INK: &str = "#23201c";
const FADED: &str = "#7a7166";
const ACCENT: &str = "#e8551f";
const AMBER: &str = "#f4b544";
const LIGHT: &str = "#f4efe6";
const MUTED: &str = "#a89f91";

/// The two sizes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Size {
    /// 1200 × 630: `X`, `LinkedIn`, link previews.
    Landscape,
    /// 1080 × 1350: portrait, for phones.
    Portrait,
}

impl Size {
    /// Width and height in pixels.
    pub fn pixels(self) -> (u32, u32) {
        match self {
            Size::Landscape => (1200, 630),
            Size::Portrait => (1080, 1350),
        }
    }

    /// Parse `landscape` or `portrait`.
    pub fn parse(s: &str) -> Option<Size> {
        match s {
            "landscape" | "1200x630" => Some(Size::Landscape),
            "portrait" | "1080x1350" => Some(Size::Portrait),
            _ => None,
        }
    }
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn text(x: f64, y: f64, size: f64, weight: u16, fill: &str, anchor: &str, s: &str) -> String {
    format!(
        "<text x=\"{x:.1}\" y=\"{y:.1}\" font-family=\"{FAMILY}\" font-size=\"{size:.1}\" font-weight=\"{weight}\" fill=\"{fill}\" text-anchor=\"{anchor}\" xml:space=\"preserve\">{}</text>",
        esc(s)
    )
}

/// A paper rectangle with torn (zigzag) top and bottom edges.
fn paper(x: f64, y: f64, w: f64, h: f64) -> String {
    let tooth = 14.0;
    let depth = 7.0;
    let n = (w / tooth).floor() as usize;
    let step = w / n as f64;
    let mut d = format!("M{x:.1},{:.1}", y + depth);
    for i in 0..n {
        let x0 = x + step * i as f64;
        d.push_str(&format!(
            " L{:.1},{y:.1} L{:.1},{:.1}",
            x0 + step / 2.0,
            x0 + step,
            y + depth
        ));
    }
    d.push_str(&format!(" L{:.1},{:.1}", x + w, y + h - depth));
    for i in (0..n).rev() {
        let x0 = x + step * i as f64;
        d.push_str(&format!(
            " L{:.1},{:.1} L{x0:.1},{:.1}",
            x0 + step / 2.0,
            y + h,
            y + h - depth
        ));
    }
    d.push('Z');
    format!("<path d=\"{d}\" fill=\"{PAPER}\"/>")
}

/// A dotted line from label to value, in characters.
fn leader(label: &str, value: &str, width: usize) -> String {
    let used = label.chars().count() + value.chars().count() + 2;
    if used >= width {
        return format!("{label} {value}");
    }
    format!("{label} {} {value}", ".".repeat(width - used))
}

fn dashed(x1: f64, x2: f64, y: f64, color: &str) -> String {
    format!(
        "<line x1=\"{x1:.1}\" y1=\"{y:.1}\" x2=\"{x2:.1}\" y2=\"{y:.1}\" stroke=\"{color}\" stroke-width=\"2\" stroke-dasharray=\"6 6\"/>"
    )
}

/// The operator-type stamp: a rotated, bordered label.
fn stamp(cx: f64, cy: f64, size: f64, name: &str) -> String {
    let w = name.chars().count() as f64 * size * ADVANCE + size * 1.6;
    let h = size * 2.1;
    format!(
        "<g transform=\"rotate(-5 {cx:.1} {cy:.1})\"><rect x=\"{:.1}\" y=\"{:.1}\" width=\"{w:.1}\" height=\"{h:.1}\" rx=\"6\" fill=\"none\" stroke=\"{ACCENT}\" stroke-width=\"4\"/>{}</g>",
        cx - w / 2.0,
        cy - h / 2.0,
        text(cx, cy + size * 0.36, size, 800, ACCENT, "middle", name)
    )
}

fn pill(x: f64, y: f64, size: f64, s: &str, anchor_left: bool) -> String {
    let label = format!("$ {s}");
    let w = label.chars().count() as f64 * size * ADVANCE + size * 1.6;
    let h = size * 2.0;
    let left = if anchor_left { x } else { x - w / 2.0 };
    format!(
        "<rect x=\"{left:.1}\" y=\"{y:.1}\" width=\"{w:.1}\" height=\"{h:.1}\" rx=\"{:.1}\" fill=\"{LIGHT}\"/>{}",
        h / 2.0,
        text(
            left + size * 0.8,
            y + h * 0.66,
            size,
            800,
            INK,
            "start",
            &label
        )
    )
}

/// The value a receipt row shows in a narrow column: time, else money, else
/// the count.
fn short_value(l: &Line) -> String {
    if l.key == "destructive" {
        return format!("{}x", count(l.count));
    }
    if l.seconds > 0 {
        duration(l.seconds)
    } else if l.usd >= 0.005 {
        money(l.usd)
    } else {
        count(l.count)
    }
}

fn shown(r: &Receipt) -> Vec<&Line> {
    r.categories.iter().filter(|l| l.count > 0).collect()
}

fn period(r: &Receipt) -> String {
    if r.window.days == 7 {
        "in the last 7 days".to_owned()
    } else {
        format!("in the last {} days", r.window.days)
    }
}

fn agent_time(r: &Receipt) -> String {
    let n = r.sessions;
    format!(
        "of agent time across {} session{}",
        count(n),
        if n == 1 { "" } else { "s" }
    )
}

fn dollars_note(r: &Receipt) -> &'static str {
    if r.billing == "api-equivalent" {
        "API-equivalent"
    } else {
        "at API prices"
    }
}

fn landscape(r: &Receipt) -> String {
    let (w, h) = (1200.0, 630.0);
    let mut s = String::new();
    s.push_str(&format!(
        "<rect width=\"{w}\" height=\"{h}\" fill=\"{NIGHT}\"/>"
    ));
    let when = span_text(&r.window.since, &r.window.until);
    s.push_str(&text(
        64.0,
        82.0,
        19.0,
        800,
        AMBER,
        "start",
        &format!("FOREMAIN AUDIT · {when}"),
    ));
    s.push_str(&text(
        64.0,
        140.0,
        32.0,
        400,
        LIGHT,
        "start",
        "My AI agents wasted",
    ));
    s.push_str(&text(
        58.0,
        238.0,
        100.0,
        800,
        LIGHT,
        "start",
        &duration(r.wasted.seconds),
    ));
    s.push_str(&text(
        64.0,
        274.0,
        20.0,
        400,
        MUTED,
        "start",
        &agent_time(r),
    ));
    s.push_str(&text(
        64.0,
        332.0,
        40.0,
        800,
        AMBER,
        "start",
        &format!("+ {} in tokens", money(r.wasted.usd)),
    ));
    s.push_str(&text(
        64.0,
        364.0,
        20.0,
        400,
        MUTED,
        "start",
        &format!("{}, {}", dollars_note(r), period(r)),
    ));
    let size = 22.0;
    let sw = r.operator_type.name.chars().count() as f64 * size * ADVANCE + size * 1.6;
    s.push_str(&stamp(
        64.0 + sw / 2.0 + 6.0,
        436.0,
        size,
        r.operator_type.name,
    ));
    s.push_str(&pill(64.0, 512.0, 26.0, COMMAND, true));
    s.push_str(&text(
        64.0,
        598.0,
        16.0,
        400,
        MUTED,
        "start",
        "read-only · runs on your machine · nothing leaves it",
    ));

    // The receipt.
    let (px, py, pw, ph) = (690.0, 34.0, 456.0, 562.0);
    s.push_str(&paper(px, py, pw, ph));
    let fs = 15.0;
    let chars = ((pw - 48.0) / (fs * ADVANCE)).floor() as usize;
    let left = px + 24.0;
    let mut y = py + 52.0;
    s.push_str(&text(
        px + pw / 2.0,
        y,
        20.0,
        800,
        INK,
        "middle",
        "FOREMAIN AUDIT",
    ));
    y += 26.0;
    s.push_str(&text(
        px + pw / 2.0,
        y,
        14.0,
        400,
        FADED,
        "middle",
        &format!("{} · {} sessions", when, count(r.sessions)),
    ));
    y += 22.0;
    s.push_str(&dashed(left, px + pw - 24.0, y, FADED));
    y += 30.0;
    let rows = shown(r);
    let gap = if rows.len() > 6 { 27.0 } else { 32.0 };
    for l in &rows {
        s.push_str(&text(
            left,
            y,
            fs,
            400,
            INK,
            "start",
            &leader(l.label, &short_value(l), chars),
        ));
        y += gap;
    }
    if rows.is_empty() {
        s.push_str(&text(left, y, fs, 400, INK, "start", "Nothing to report."));
        y += gap;
    }
    y += 2.0;
    s.push_str(&dashed(left, px + pw - 24.0, y - 14.0, FADED));
    y += 14.0;
    s.push_str(&text(left, y, 19.0, 800, INK, "start", "WASTED"));
    s.push_str(&text(
        px + pw - 24.0,
        y,
        19.0,
        800,
        INK,
        "end",
        &duration(r.wasted.seconds),
    ));
    y += 26.0;
    s.push_str(&text(
        px + pw - 24.0,
        y,
        19.0,
        800,
        INK,
        "end",
        &money(r.wasted.usd),
    ));
    y += 34.0;
    for line in wrap(&format!("\u{201c}{}\u{201d}", r.closing), chars)
        .iter()
        .take(3)
    {
        s.push_str(&text(left, y, 14.0, 400, FADED, "start", line));
        y += 20.0;
    }
    s
}

fn portrait(r: &Receipt) -> String {
    let (w, h) = (1080.0, 1350.0);
    let mut s = String::new();
    s.push_str(&format!(
        "<rect width=\"{w}\" height=\"{h}\" fill=\"{NIGHT}\"/>"
    ));
    let when = span_text(&r.window.since, &r.window.until);
    s.push_str(&text(
        w / 2.0,
        80.0,
        30.0,
        400,
        LIGHT,
        "middle",
        "My AI agents wasted",
    ));
    s.push_str(&text(
        w / 2.0,
        180.0,
        104.0,
        800,
        LIGHT,
        "middle",
        &duration(r.wasted.seconds),
    ));
    s.push_str(&text(
        w / 2.0,
        220.0,
        20.0,
        400,
        MUTED,
        "middle",
        &agent_time(r),
    ));
    s.push_str(&text(
        w / 2.0,
        274.0,
        38.0,
        800,
        AMBER,
        "middle",
        &format!("+ {} in tokens", money(r.wasted.usd)),
    ));
    s.push_str(&text(
        w / 2.0,
        306.0,
        19.0,
        400,
        MUTED,
        "middle",
        &format!("{}, {}", dollars_note(r), period(r)),
    ));
    let (px, py, pw, ph) = (90.0, 340.0, 900.0, 836.0);
    s.push_str(&paper(px, py, pw, ph));
    let fs = 22.0;
    let left = px + 44.0;
    let right = px + pw - 44.0;
    let chars = ((right - left) / (fs * ADVANCE)).floor() as usize;
    let mut y = py + 72.0;
    s.push_str(&text(
        w / 2.0,
        y,
        30.0,
        800,
        INK,
        "middle",
        "FOREMAIN AUDIT",
    ));
    y += 36.0;
    let sessions = format!(
        "{} · {} sessions · {} model calls",
        when,
        count(r.sessions),
        count(r.model_calls)
    );
    s.push_str(&text(w / 2.0, y, 18.0, 400, FADED, "middle", &sessions));
    y += 30.0;
    s.push_str(&dashed(left, right, y, FADED));
    y += 46.0;
    let rows = shown(r);
    let gap = if rows.len() > 6 { 50.0 } else { 60.0 };
    for l in &rows {
        s.push_str(&text(
            left,
            y,
            fs,
            400,
            INK,
            "start",
            &leader(l.label, &short_value(l), chars),
        ));
        let sub = format!("{} {} · fix: {}", count(l.count), l.unit, l.fix);
        s.push_str(&text(
            left + 20.0,
            y + 22.0,
            15.0,
            400,
            FADED,
            "start",
            &sub,
        ));
        y += gap;
    }
    if rows.is_empty() {
        s.push_str(&text(left, y, fs, 400, INK, "start", "Nothing to report."));
        y += gap;
    }
    s.push_str(&dashed(left, right, y - 16.0, FADED));
    y += 26.0;
    s.push_str(&text(left, y, 28.0, 800, INK, "start", "WASTED"));
    s.push_str(&text(
        right,
        y,
        28.0,
        800,
        INK,
        "end",
        &format!("{}  {}", duration(r.wasted.seconds), money(r.wasted.usd)),
    ));
    y += 40.0;
    if r.spend_usd > 0.0 {
        let share = 100.0 * r.wasted.usd / r.spend_usd;
        s.push_str(&text(
            right,
            y,
            17.0,
            400,
            FADED,
            "end",
            &format!("{share:.0}% of {} spent", money(r.spend_usd)),
        ));
    }
    y += 60.0;
    s.push_str(&stamp(w / 2.0, y, 28.0, r.operator_type.name));
    y += 84.0;
    for line in wrap(
        &format!("\u{201c}{}\u{201d}", r.closing),
        ((right - left) / (19.0 * ADVANCE)) as usize,
    )
    .iter()
    .take(3)
    {
        s.push_str(&text(w / 2.0, y, 19.0, 400, FADED, "middle", line));
        y += 28.0;
    }
    s.push_str(&pill(w / 2.0, 1206.0, 32.0, COMMAND, false));
    s.push_str(&text(
        w / 2.0,
        1312.0,
        18.0,
        400,
        MUTED,
        "middle",
        "read-only · runs on your machine · nothing leaves it",
    ));
    s
}

/// The image as SVG.
pub fn svg(r: &Receipt, size: Size) -> String {
    let (w, h) = size.pixels();
    let body = match size {
        Size::Landscape => landscape(r),
        Size::Portrait => portrait(r),
    };
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\">{body}</svg>" // no-personal: allow (a URL the image or the post page needs)
    )
}

/// Render SVG to PNG with only the compiled-in fonts.
pub fn png(svg: &str) -> Result<Vec<u8>, String> {
    let mut db = usvg::fontdb::Database::new();
    db.load_font_data(REGULAR.to_vec());
    db.load_font_data(BOLD.to_vec());
    let opt = usvg::Options {
        font_family: FAMILY.to_owned(),
        fontdb: Arc::new(db),
        ..usvg::Options::default()
    };
    let tree = usvg::Tree::from_str(svg, &opt)
        .map_err(|e| format!("the image's SVG did not parse: {e}"))?;
    let size = tree.size().to_int_size();
    let mut pixmap = tiny_skia::Pixmap::new(size.width(), size.height()).ok_or("empty image")?;
    resvg::render(&tree, tiny_skia::Transform::default(), &mut pixmap.as_mut());
    pixmap
        .encode_png()
        .map_err(|e| format!("PNG encoding failed: {e}"))
}

/// The post text `--share` prefills: numbers and the command only.
pub fn post_text(r: &Receipt) -> String {
    format!(
        "My AI agents wasted {} and {} in tokens ({}) {}.\nOperator type: {}.\n\nRead-only, runs on your machine, nothing leaves it:\n{COMMAND}",
        duration(r.wasted.seconds),
        money(r.wasted.usd),
        dollars_note(r),
        period(r),
        r.operator_type.name
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaders_fill_the_width() {
        assert_eq!(leader("Ab", "1m", 10), "Ab .... 1m");
        assert_eq!(
            leader("A very long label", "1m", 10),
            "A very long label 1m"
        );
    }

    #[test]
    fn fonts_are_the_embedded_family() {
        let mut db = usvg::fontdb::Database::new();
        db.load_font_data(REGULAR.to_vec());
        db.load_font_data(BOLD.to_vec());
        let families: Vec<String> = db
            .faces()
            .flat_map(|f| f.families.iter().map(|(n, _)| n.clone()))
            .collect();
        assert!(families.iter().all(|f| f == FAMILY), "{families:?}");
        assert_eq!(db.len(), 2);
    }
}
