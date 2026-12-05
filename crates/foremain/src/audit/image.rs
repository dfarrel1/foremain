//! The share image (design 35.9): the biggest finding, its number and its
//! fix, drawn as SVG from the receipt's numbers and rendered to PNG
//! in-process with the two fonts compiled in, so nothing is fetched and no
//! installed font is used. It carries only what the terminal receipt
//! carries.

#![allow(clippy::many_single_char_names, clippy::too_many_lines)]

use std::sync::Arc;

use resvg::{tiny_skia, usvg};

use super::fmt::{share, tokens};
use super::render::{Receipt, size_text, span_text, wrap};

const REGULAR: &[u8] = include_bytes!("../../assets/fonts/JetBrainsMonoNL-Regular.ttf");
const BOLD: &[u8] = include_bytes!("../../assets/fonts/JetBrainsMonoNL-ExtraBold.ttf");
const FAMILY: &str = "JetBrains Mono NL";
/// Advance of one character, as a share of the font size.
const ADVANCE: f64 = 0.6;

/// The command every image ends with.
pub const COMMAND: &str = "foremain audit";

/// Where to get it, under the command.
pub const WHERE: &str = "github.com/dfarrel1/foremain"; // no-personal: allow (the project's public page)

const NIGHT: &str = "#16130f";
const INK: &str = "#23201c";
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

fn api(r: &Receipt) -> &'static str {
    if r.billing == "api-equivalent" {
        "API-equiv."
    } else {
        "at API rates"
    }
}

/// The lines every image carries, in order: what it is, the finding, its
/// size, its fix, and the work share.
struct Lines {
    head: String,
    title: String,
    size: String,
    fix: String,
    work: String,
}

fn lines(r: &Receipt) -> Lines {
    let head = format!(
        "FOREMAIN AUDIT · {}",
        span_text(&r.window.since, &r.window.until)
    );
    let work = format!(
        "Work was {} of {} weighted tokens; overhead {}.",
        share(r.tokens.work),
        tokens(r.tokens.weighted),
        share(r.tokens.overhead)
    );
    match r.findings.first() {
        Some(f) => Lines {
            head,
            title: format!(
                "Biggest waste in my agents' week: {}.",
                f.title.to_lowercase()
            ),
            size: size_text(f, api(r)),
            fix: format!("Fix: {}", f.fix),
            work,
        },
        None => Lines {
            head,
            title: "No waste found by any rule in my agents' week.".to_owned(),
            size: String::new(),
            fix: String::new(),
            work,
        },
    }
}

#[allow(clippy::too_many_arguments)]
fn block(
    s: &mut String,
    x: f64,
    y: &mut f64,
    size: f64,
    weight: u16,
    fill: &str,
    chars: usize,
    body: &str,
    gap: f64,
) {
    for l in wrap(body, chars) {
        s.push_str(&text(x, *y, size, weight, fill, "start", &l));
        *y += size * 1.3;
    }
    *y += gap;
}

fn chars_for(width: f64, size: f64) -> usize {
    (width / (size * ADVANCE)).floor() as usize
}

fn landscape(r: &Receipt) -> String {
    let (w, h) = (1200.0, 630.0);
    let l = lines(r);
    let mut s = format!("<rect width=\"{w}\" height=\"{h}\" fill=\"{NIGHT}\"/>");
    let x = 64.0;
    let tw = w - 2.0 * x;
    let mut y = 84.0;
    block(
        &mut s,
        x,
        &mut y,
        19.0,
        800,
        AMBER,
        chars_for(tw, 19.0),
        &l.head,
        20.0,
    );
    block(
        &mut s,
        x,
        &mut y,
        30.0,
        800,
        LIGHT,
        chars_for(tw, 30.0),
        &l.title,
        16.0,
    );
    if !l.size.is_empty() {
        block(
            &mut s,
            x,
            &mut y,
            44.0,
            800,
            ACCENT,
            chars_for(tw, 44.0),
            &l.size,
            12.0,
        );
        block(
            &mut s,
            x,
            &mut y,
            21.0,
            400,
            LIGHT,
            chars_for(tw, 21.0),
            &l.fix,
            12.0,
        );
    }
    block(
        &mut s,
        x,
        &mut y,
        19.0,
        400,
        MUTED,
        chars_for(tw, 19.0),
        &l.work,
        0.0,
    );
    s.push_str(&pill(x, h - 92.0, 26.0, COMMAND, true));
    s.push_str(&text(w - x, h - 80.0, 16.0, 400, MUTED, "end", WHERE));
    s.push_str(&text(
        w - x,
        h - 56.0,
        16.0,
        400,
        MUTED,
        "end",
        "read-only · nothing leaves the machine",
    ));
    s
}

fn portrait(r: &Receipt) -> String {
    let (w, h) = (1080.0, 1350.0);
    let l = lines(r);
    let mut s = format!("<rect width=\"{w}\" height=\"{h}\" fill=\"{NIGHT}\"/>");
    let x = 72.0;
    let tw = w - 2.0 * x;
    let mut y = 130.0;
    block(
        &mut s,
        x,
        &mut y,
        24.0,
        800,
        AMBER,
        chars_for(tw, 24.0),
        &l.head,
        48.0,
    );
    block(
        &mut s,
        x,
        &mut y,
        44.0,
        800,
        LIGHT,
        chars_for(tw, 44.0),
        &l.title,
        40.0,
    );
    if !l.size.is_empty() {
        block(
            &mut s,
            x,
            &mut y,
            56.0,
            800,
            ACCENT,
            chars_for(tw, 56.0),
            &l.size,
            36.0,
        );
        block(
            &mut s,
            x,
            &mut y,
            30.0,
            400,
            LIGHT,
            chars_for(tw, 30.0),
            &l.fix,
            36.0,
        );
    }
    block(
        &mut s,
        x,
        &mut y,
        26.0,
        400,
        MUTED,
        chars_for(tw, 26.0),
        &l.work,
        0.0,
    );
    s.push_str(&pill(w / 2.0, 1180.0, 32.0, COMMAND, false));
    s.push_str(&text(w / 2.0, 1270.0, 20.0, 400, MUTED, "middle", WHERE));
    s.push_str(&text(
        w / 2.0,
        1306.0,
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

/// The post text `--share` prefills: numbers, the fix and the command only.
pub fn post_text(r: &Receipt) -> String {
    let l = lines(r);
    let mut t = l.title.clone();
    if !l.size.is_empty() {
        t.push_str(&format!(" {}.\n{}", l.size, l.fix));
    }
    format!(
        "{t}\n{}\n\nRead-only, runs on your machine, nothing leaves it:\ncurl -fsSL https://raw.githubusercontent.com/dfarrel1/foremain/main/install.sh | sh -s -- --audit", // no-personal: allow (the project's public install script)
        l.work
    )
}

#[cfg(test)]
mod tests {
    use super::*;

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
