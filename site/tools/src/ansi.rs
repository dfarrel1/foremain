//! A terminal screen with ANSI colour codes, as HTML spans.
//!
//! `tmux capture-pane -e` prints the screen with SGR sequences (`ESC [ ... m`).
//! Each run of text with one style becomes a `<span>` whose classes name the
//! terminal colour (`f0`..`f15` foreground, `b0`..`b15` background) and the
//! attributes (`bo` bold, `di` dim, `it` italic, `ul` underline). The page's
//! stylesheet maps the sixteen terminal colours to its light and dark themes,
//! the way a terminal's own palette does.

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Style {
    fg: Option<u8>,
    bg: Option<u8>,
    bold: bool,
    dim: bool,
    italic: bool,
    underline: bool,
    reverse: bool,
}

impl Style {
    fn classes(self) -> String {
        let (mut fg, mut bg) = (self.fg, self.bg);
        let mut out: Vec<String> = Vec::new();
        if self.reverse {
            std::mem::swap(&mut fg, &mut bg);
            if fg.is_none() {
                out.push("rf".into()); // the default background as text colour
            }
            if bg.is_none() {
                out.push("rb".into()); // the default text colour as background
            }
        }
        if let Some(c) = fg {
            out.push(format!("f{c}"));
        }
        if let Some(c) = bg {
            out.push(format!("b{c}"));
        }
        for (on, class) in [
            (self.bold, "bo"),
            (self.dim, "di"),
            (self.italic, "it"),
            (self.underline, "ul"),
        ] {
            if on {
                out.push(class.into());
            }
        }
        out.join(" ")
    }
}

/// The nearest of the sixteen terminal colours to an RGB value.
fn nearest(r: u8, g: u8, b: u8) -> u8 {
    const BASIC: [(u8, u8, u8); 16] = [
        (0, 0, 0),
        (205, 0, 0),
        (0, 205, 0),
        (205, 205, 0),
        (0, 0, 238),
        (205, 0, 205),
        (0, 205, 205),
        (229, 229, 229),
        (127, 127, 127),
        (255, 0, 0),
        (0, 255, 0),
        (255, 255, 0),
        (92, 92, 255),
        (255, 0, 255),
        (0, 255, 255),
        (255, 255, 255),
    ];
    let d = |&(x, y, z): &(u8, u8, u8)| {
        let dx = i32::from(x) - i32::from(r);
        let dy = i32::from(y) - i32::from(g);
        let dz = i32::from(z) - i32::from(b);
        dx * dx + dy * dy + dz * dz
    };
    let mut best = 0;
    for (i, c) in BASIC.iter().enumerate() {
        if d(c) < d(&BASIC[best]) {
            best = i;
        }
    }
    u8::try_from(best).unwrap_or(7)
}

/// A 256-colour index as one of the sixteen.
fn indexed(n: u16) -> u8 {
    match n {
        0..=15 => u8::try_from(n).unwrap_or(7),
        16..=231 => {
            let n = n - 16;
            let level = |v: u16| -> u8 {
                if v == 0 {
                    0
                } else {
                    u8::try_from(55 + v * 40).unwrap_or(255)
                }
            };
            nearest(level(n / 36), level((n / 6) % 6), level(n % 6))
        }
        _ => {
            let v = u8::try_from(8 + (n.min(255) - 232) * 10).unwrap_or(255);
            nearest(v, v, v)
        }
    }
}

fn apply(style: &mut Style, params: &str) {
    let nums: Vec<u16> = if params.is_empty() {
        vec![0]
    } else {
        params
            .split([';', ':'])
            .map(|p| p.parse().unwrap_or(0))
            .collect()
    };
    let mut i = 0;
    while i < nums.len() {
        let n = nums[i];
        match n {
            0 => *style = Style::default(),
            1 => style.bold = true,
            2 => style.dim = true,
            3 => style.italic = true,
            4 => style.underline = true,
            7 => style.reverse = true,
            22 => {
                style.bold = false;
                style.dim = false;
            }
            23 => style.italic = false,
            24 => style.underline = false,
            27 => style.reverse = false,
            30..=37 => style.fg = Some(u8::try_from(n - 30).unwrap_or(7)),
            39 => style.fg = None,
            40..=47 => style.bg = Some(u8::try_from(n - 40).unwrap_or(0)),
            49 => style.bg = None,
            90..=97 => style.fg = Some(u8::try_from(n - 90 + 8).unwrap_or(15)),
            100..=107 => style.bg = Some(u8::try_from(n - 100 + 8).unwrap_or(8)),
            38 | 48 => {
                let colour = match nums.get(i + 1) {
                    Some(5) => {
                        let c = nums.get(i + 2).copied().map(indexed);
                        i += 2;
                        c
                    }
                    Some(2) => {
                        let ch = |k: usize| {
                            u8::try_from(nums.get(i + k).copied().unwrap_or(0)).unwrap_or(255)
                        };
                        let c = nearest(ch(2), ch(3), ch(4));
                        i += 4;
                        Some(c)
                    }
                    _ => None,
                };
                if n == 38 {
                    style.fg = colour;
                } else {
                    style.bg = colour;
                }
            }
            _ => {}
        }
        i += 1;
    }
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Convert a captured screen to HTML: one line per screen line, styled runs
/// as spans, trailing blank lines dropped.
pub fn to_html(screen: &str) -> String {
    let mut style = Style::default();
    let mut lines = Vec::new();
    for raw in screen.lines() {
        let mut out = String::new();
        let mut run = String::new();
        let mut run_style = style;
        let flush = |out: &mut String, run: &mut String, st: Style| {
            if run.is_empty() {
                return;
            }
            let c = st.classes();
            if c.is_empty() {
                out.push_str(&escape(run));
            } else {
                out.push_str(&format!("<span class=\"{c}\">{}</span>", escape(run)));
            }
            run.clear();
        };
        let mut chars = raw.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '\u{1b}' {
                if chars.peek() == Some(&'[') {
                    chars.next();
                    let mut params = String::new();
                    let mut fin = ' ';
                    for c in chars.by_ref() {
                        if c.is_ascii_alphabetic() || c == '~' {
                            fin = c;
                            break;
                        }
                        params.push(c);
                    }
                    if fin == 'm' {
                        let mut next = style;
                        apply(&mut next, &params);
                        if next != style {
                            flush(&mut out, &mut run, run_style);
                            style = next;
                            run_style = style;
                        }
                    }
                } else {
                    chars.next();
                }
                continue;
            }
            if run.is_empty() {
                run_style = style;
            }
            run.push(ch);
        }
        flush(&mut out, &mut run, run_style);
        lines.push(out.trim_end().to_owned());
    }
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::to_html;

    #[test]
    fn colours_and_reset() {
        let html = to_html("\u{1b}[1m\u{1b}[36mtop\u{1b}[0m plain <x>");
        assert_eq!(html, "<span class=\"f6 bo\">top</span> plain &lt;x&gt;");
    }

    #[test]
    fn indexed_and_rgb_fall_to_sixteen() {
        assert_eq!(
            to_html("\u{1b}[38;5;9mr\u{1b}[39m"),
            "<span class=\"f9\">r</span>"
        );
        assert_eq!(
            to_html("\u{1b}[38;2;0;200;0mg"),
            "<span class=\"f2\">g</span>"
        );
    }

    #[test]
    fn reverse_without_colours() {
        assert_eq!(
            to_html("\u{1b}[7msel\u{1b}[27m"),
            "<span class=\"rf rb\">sel</span>"
        );
    }
}
