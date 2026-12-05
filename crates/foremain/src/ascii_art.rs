//! Checks for text pictures: the art on fun cards (`foremain fun check`) and
//! the box-and-arrow diagrams in Markdown code blocks (`foremain ci
//! ascii-art`). A picture passes only when every character is one column
//! wide in every terminal and its strokes line up; a finding names the line,
//! the column and the rule broken.
//!
//! Every rule works on a grid of characters, so a column is a character
//! index: the width rule guarantees that index and screen column agree.

use std::fmt;

use unicode_width::UnicodeWidthChar;

/// The widest card art line: the card face's text width.
pub const CARD_WIDTH: usize = 56;

/// The widest diagram line in a document.
pub const DOC_WIDTH: usize = 100;

/// A rule a picture can break.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rule {
    /// A character is not one column wide in every terminal.
    Width,
    /// A tab: its width depends on the terminal.
    Tab,
    /// Spaces at the end of a line: the picture must not depend on them.
    Trailing,
    /// A line is wider than the panel or page allows.
    TooWide,
    /// A vertical stroke moves one column between rows.
    Drift,
    /// A word touches a vertical stroke with no space between.
    LabelTouch,
    /// A word sits in a vertical stroke's column, cutting the stroke.
    LabelCross,
    /// A `+` corner is missing its horizontal or its vertical edge.
    Corner,
    /// A horizontal line or arrow ends without reaching a box edge.
    OpenLine,
    /// A vertical line or arrow ends without reaching a box edge.
    OpenVertical,
    /// An arrow head does not touch a box edge.
    Head,
    /// A column of text (after two or more spaces) starts one column off
    /// the same column on other lines.
    Lane,
}

impl Rule {
    /// The rule's name, as findings print it.
    pub fn name(self) -> &'static str {
        match self {
            Rule::Width => "width",
            Rule::Tab => "tab",
            Rule::Trailing => "trailing-space",
            Rule::TooWide => "too-wide",
            Rule::Drift => "drift",
            Rule::LabelTouch => "label-touches-stroke",
            Rule::LabelCross => "label-crosses-stroke",
            Rule::Corner => "corner",
            Rule::OpenLine => "open-line",
            Rule::OpenVertical => "open-vertical",
            Rule::Head => "arrow-head",
            Rule::Lane => "lane-drift",
        }
    }
}

/// One broken rule, at a 1-based line and column of the picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// Line, from 1.
    pub line: usize,
    /// Column, from 1.
    pub col: usize,
    /// The rule broken.
    pub rule: Rule,
    /// What is wrong there.
    pub detail: String,
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "line {} col {}: {}: {}",
            self.line,
            self.col,
            self.rule.name(),
            self.detail
        )
    }
}

const VERTICAL: &[char] = &['|', '│', '║', '┃', '┆', '┊', '╎', '┇', '┋'];

fn is_vertical(c: char) -> bool {
    VERTICAL.contains(&c)
}

struct Grid {
    rows: Vec<Vec<char>>,
}

impl Grid {
    fn new<S: AsRef<str>>(lines: &[S]) -> Grid {
        Grid {
            rows: lines.iter().map(|l| l.as_ref().chars().collect()).collect(),
        }
    }

    /// The character at row `r`, column `c`; a space off the grid.
    fn at(&self, r: isize, c: isize) -> char {
        if r < 0 || c < 0 {
            return ' ';
        }
        #[allow(clippy::cast_sign_loss)]
        self.rows
            .get(r as usize)
            .and_then(|row| row.get(c as usize))
            .copied()
            .unwrap_or(' ')
    }

    fn height(&self) -> usize {
        self.rows.len()
    }

    fn width(&self) -> usize {
        self.rows.iter().map(Vec::len).max().unwrap_or(0)
    }
}

#[allow(clippy::cast_possible_wrap)]
fn i(n: usize) -> isize {
    n as isize
}

fn finding(r: usize, c: usize, rule: Rule, detail: String) -> Finding {
    Finding {
        line: r + 1,
        col: c + 1,
        rule,
        detail,
    }
}

/// Why `ch` is not one column wide everywhere, or `None` when it is.
pub fn width_problem(ch: char) -> Option<String> {
    let narrow = ch.width();
    // unicode-width narrows some East Asian Ambiguous characters (Greek, Cyrillic) in its CJK
    // width; the property itself says they can be wide, so they are refused too.
    let wide = if is_ambiguous(ch) {
        Some(2)
    } else {
        ch.width_cjk()
    };
    if narrow == Some(1) && wide == Some(1) {
        return None;
    }
    let cols = |w: Option<usize>| w.map_or_else(|| "no".to_owned(), |n| n.to_string());
    Some(format!(
        "U+{:04X} {ch:?} is {} column(s) in most terminals and {} where East Asian ambiguous characters are wide; use a plain ASCII character",
        u32::from(ch),
        cols(narrow),
        cols(wide)
    ))
}

fn is_ambiguous(ch: char) -> bool {
    let c = u32::from(ch);
    AMBIGUOUS
        .binary_search_by(|&(a, b)| {
            if b < c {
                std::cmp::Ordering::Less
            } else if a > c {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// East Asian Width property value A (Ambiguous), Unicode 17.0.0, as inclusive ranges.
const AMBIGUOUS: &[(u32, u32)] = &[
    (0x00A1, 0x00A1),
    (0x00A4, 0x00A4),
    (0x00A7, 0x00A8),
    (0x00AA, 0x00AA),
    (0x00AD, 0x00AE),
    (0x00B0, 0x00B4),
    (0x00B6, 0x00BA),
    (0x00BC, 0x00BF),
    (0x00C6, 0x00C6),
    (0x00D0, 0x00D0),
    (0x00D7, 0x00D8),
    (0x00DE, 0x00E1),
    (0x00E6, 0x00E6),
    (0x00E8, 0x00EA),
    (0x00EC, 0x00ED),
    (0x00F0, 0x00F0),
    (0x00F2, 0x00F3),
    (0x00F7, 0x00FA),
    (0x00FC, 0x00FC),
    (0x00FE, 0x00FE),
    (0x0101, 0x0101),
    (0x0111, 0x0111),
    (0x0113, 0x0113),
    (0x011B, 0x011B),
    (0x0126, 0x0127),
    (0x012B, 0x012B),
    (0x0131, 0x0133),
    (0x0138, 0x0138),
    (0x013F, 0x0142),
    (0x0144, 0x0144),
    (0x0148, 0x014B),
    (0x014D, 0x014D),
    (0x0152, 0x0153),
    (0x0166, 0x0167),
    (0x016B, 0x016B),
    (0x01CE, 0x01CE),
    (0x01D0, 0x01D0),
    (0x01D2, 0x01D2),
    (0x01D4, 0x01D4),
    (0x01D6, 0x01D6),
    (0x01D8, 0x01D8),
    (0x01DA, 0x01DA),
    (0x01DC, 0x01DC),
    (0x0251, 0x0251),
    (0x0261, 0x0261),
    (0x02C4, 0x02C4),
    (0x02C7, 0x02C7),
    (0x02C9, 0x02CB),
    (0x02CD, 0x02CD),
    (0x02D0, 0x02D0),
    (0x02D8, 0x02DB),
    (0x02DD, 0x02DD),
    (0x02DF, 0x02DF),
    (0x0300, 0x036F),
    (0x0391, 0x03A1),
    (0x03A3, 0x03A9),
    (0x03B1, 0x03C1),
    (0x03C3, 0x03C9),
    (0x0401, 0x0401),
    (0x0410, 0x044F),
    (0x0451, 0x0451),
    (0x2010, 0x2010),
    (0x2013, 0x2016),
    (0x2018, 0x2019),
    (0x201C, 0x201D),
    (0x2020, 0x2022),
    (0x2024, 0x2027),
    (0x2030, 0x2030),
    (0x2032, 0x2033),
    (0x2035, 0x2035),
    (0x203B, 0x203B),
    (0x203E, 0x203E),
    (0x2074, 0x2074),
    (0x207F, 0x207F),
    (0x2081, 0x2084),
    (0x20AC, 0x20AC),
    (0x2103, 0x2103),
    (0x2105, 0x2105),
    (0x2109, 0x2109),
    (0x2113, 0x2113),
    (0x2116, 0x2116),
    (0x2121, 0x2122),
    (0x2126, 0x2126),
    (0x212B, 0x212B),
    (0x2153, 0x2154),
    (0x215B, 0x215E),
    (0x2160, 0x216B),
    (0x2170, 0x2179),
    (0x2189, 0x2189),
    (0x2190, 0x2199),
    (0x21B8, 0x21B9),
    (0x21D2, 0x21D2),
    (0x21D4, 0x21D4),
    (0x21E7, 0x21E7),
    (0x2200, 0x2200),
    (0x2202, 0x2203),
    (0x2207, 0x2208),
    (0x220B, 0x220B),
    (0x220F, 0x220F),
    (0x2211, 0x2211),
    (0x2215, 0x2215),
    (0x221A, 0x221A),
    (0x221D, 0x2220),
    (0x2223, 0x2223),
    (0x2225, 0x2225),
    (0x2227, 0x222C),
    (0x222E, 0x222E),
    (0x2234, 0x2237),
    (0x223C, 0x223D),
    (0x2248, 0x2248),
    (0x224C, 0x224C),
    (0x2252, 0x2252),
    (0x2260, 0x2261),
    (0x2264, 0x2267),
    (0x226A, 0x226B),
    (0x226E, 0x226F),
    (0x2282, 0x2283),
    (0x2286, 0x2287),
    (0x2295, 0x2295),
    (0x2299, 0x2299),
    (0x22A5, 0x22A5),
    (0x22BF, 0x22BF),
    (0x2312, 0x2312),
    (0x2460, 0x24E9),
    (0x24EB, 0x254B),
    (0x2550, 0x2573),
    (0x2580, 0x258F),
    (0x2592, 0x2595),
    (0x25A0, 0x25A1),
    (0x25A3, 0x25A9),
    (0x25B2, 0x25B3),
    (0x25B6, 0x25B7),
    (0x25BC, 0x25BD),
    (0x25C0, 0x25C1),
    (0x25C6, 0x25C8),
    (0x25CB, 0x25CB),
    (0x25CE, 0x25D1),
    (0x25E2, 0x25E5),
    (0x25EF, 0x25EF),
    (0x2605, 0x2606),
    (0x2609, 0x2609),
    (0x260E, 0x260F),
    (0x261C, 0x261C),
    (0x261E, 0x261E),
    (0x2640, 0x2640),
    (0x2642, 0x2642),
    (0x2660, 0x2661),
    (0x2663, 0x2665),
    (0x2667, 0x266A),
    (0x266C, 0x266D),
    (0x266F, 0x266F),
    (0x269E, 0x269F),
    (0x26BF, 0x26BF),
    (0x26C6, 0x26CD),
    (0x26CF, 0x26D3),
    (0x26D5, 0x26E1),
    (0x26E3, 0x26E3),
    (0x26E8, 0x26E9),
    (0x26EB, 0x26F1),
    (0x26F4, 0x26F4),
    (0x26F6, 0x26F9),
    (0x26FB, 0x26FC),
    (0x26FE, 0x26FF),
    (0x273D, 0x273D),
    (0x2776, 0x277F),
    (0x2B56, 0x2B59),
    (0x3248, 0x324F),
    (0xE000, 0xF8FF),
    (0xFE00, 0xFE0F),
    (0xFFFD, 0xFFFD),
    (0x1F100, 0x1F10A),
    (0x1F110, 0x1F12D),
    (0x1F130, 0x1F169),
    (0x1F170, 0x1F18D),
    (0x1F18F, 0x1F190),
    (0x1F19B, 0x1F1AC),
    (0xE0100, 0xE01EF),
    (0xF0000, 0xFFFFD),
    (0x0010_0000, 0x0010_FFFD),
];

/// Word runs on a row: (start, end exclusive) of two or more ASCII letters.
fn words(row: &[char]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut c = 0;
    while c < row.len() {
        if row[c].is_ascii_alphabetic() {
            let s = c;
            while c < row.len() && row[c].is_ascii_alphabetic() {
                c += 1;
            }
            if c - s >= 2 {
                out.push((s, c));
            }
        } else {
            c += 1;
        }
    }
    out
}

/// The rules every picture meets: width, tabs, trailing spaces, line width,
/// vertical strokes in one column, words clear of strokes.
pub fn check_art<S: AsRef<str>>(lines: &[S], max_width: usize) -> Vec<Finding> {
    let mut out = Vec::new();
    for (r, line) in lines.iter().enumerate() {
        let line = line.as_ref();
        let mut bad = line.chars().enumerate().filter(|(_, ch)| *ch != '\t');
        if let Some((c, ch)) = bad.find(|(_, ch)| width_problem(*ch).is_some()) {
            let more = line
                .chars()
                .skip(c + 1)
                .filter(|ch| *ch != '\t' && width_problem(*ch).is_some())
                .count();
            let mut d = width_problem(ch).unwrap_or_default();
            if more > 0 {
                d.push_str(&format!(" ({more} more on this line)"));
            }
            out.push(finding(r, c, Rule::Width, d));
        }
        if let Some(c) = line.chars().position(|ch| ch == '\t') {
            out.push(finding(
                r,
                c,
                Rule::Tab,
                "a tab is 2 to 8 columns depending on the terminal; use spaces".into(),
            ));
        }
        let trimmed = line.trim_end_matches([' ', '\t']);
        if trimmed.len() < line.len() {
            out.push(finding(
                r,
                trimmed.chars().count(),
                Rule::Trailing,
                "spaces at the end of the line; remove them".into(),
            ));
        }
        let n = line.chars().count();
        if n > max_width {
            out.push(finding(
                r,
                max_width,
                Rule::TooWide,
                format!("{n} columns, over the {max_width} allowed"),
            ));
        }
    }
    let g = Grid::new(lines);
    let v = |r: isize, c: isize| is_vertical(g.at(r, c));
    let lone = |r: isize, c: isize| v(r, c) && !v(r, c - 1) && !v(r, c + 1);
    for r in 0..g.height().saturating_sub(1) {
        let (r0, r1) = (i(r), i(r) + 1);
        for c in 0..g.width() {
            let c = i(c);
            if !lone(r0, c) || v(r1, c) {
                continue;
            }
            for d in [c - 1, c + 1] {
                if lone(r1, d) && !v(r0, d) {
                    #[allow(clippy::cast_sign_loss)]
                    out.push(finding(
                        r + 1,
                        d as usize,
                        Rule::Drift,
                        format!(
                            "this stroke continues the one at line {} col {} one column off; put it in col {}",
                            r + 1,
                            c + 1,
                            c + 1
                        ),
                    ));
                }
            }
        }
    }
    for (r, row) in g.rows.iter().enumerate() {
        for (s, e) in words(row) {
            let word: String = row[s..e].iter().collect();
            let (rr, si, ei) = (i(r), i(s), i(e));
            if v(rr, si - 1) || v(rr, ei) {
                let c = if v(rr, si - 1) { s } else { e - 1 };
                out.push(finding(
                    r,
                    c,
                    Rule::LabelTouch,
                    format!("{word:?} touches a vertical stroke; leave a space between"),
                ));
            }
            if let Some(c) = (s..e).find(|&c| v(rr - 1, i(c)) && v(rr + 1, i(c))) {
                out.push(finding(
                    r,
                    c,
                    Rule::LabelCross,
                    format!(
                        "{word:?} sits in the column of the stroke above and below it; move the word into its own lane"
                    ),
                ));
            }
        }
    }
    out.sort_by_key(|f| (f.line, f.col, f.rule));
    out
}

/// Where each column of text starts: (row, start column, end column of its
/// first word) of every run of text that follows two or more spaces after
/// the line's first text.
fn lane_starts(g: &Grid) -> Vec<(usize, usize, usize)> {
    let mut out = Vec::new();
    for (r, row) in g.rows.iter().enumerate() {
        let Some(first) = row.iter().position(|ch| *ch != ' ') else {
            continue;
        };
        let mut c = first;
        while c < row.len() {
            if row[c] == ' ' {
                let s = c;
                while c < row.len() && row[c] == ' ' {
                    c += 1;
                }
                if c - s >= 2 && c < row.len() {
                    let e = (c..row.len()).find(|&x| row[x] == ' ').unwrap_or(row.len());
                    out.push((r, c, e));
                }
            } else {
                c += 1;
            }
        }
    }
    out
}

/// Columns of text that start one column off a column a neighbouring line
/// uses: the lines at the less used column are reported. Right-aligned
/// columns (the words end in one column) are not lanes that drift.
pub fn check_lanes<S: AsRef<str>>(lines: &[S]) -> Vec<Finding> {
    let g = Grid::new(lines);
    let starts = lane_starts(&g);
    let mut count = std::collections::BTreeMap::<usize, usize>::new();
    for (_, c, _) in &starts {
        *count.entry(*c).or_default() += 1;
    }
    let at: std::collections::BTreeMap<(usize, usize), usize> =
        starts.iter().map(|&(r, c, e)| ((r, c), e)).collect();
    let mut out = Vec::new();
    for &(r, c, e) in &starts {
        let here = count[&c];
        for other in [c.wrapping_sub(1), c + 1] {
            let there = count.get(&other).copied().unwrap_or(0);
            // Only a column a neighbouring line uses, and not right-aligned
            // with it: unrelated fields of a screen may sit one column apart.
            let near = |rr: usize| at.get(&(rr, other)).is_some_and(|&oe| oe != e);
            let beside = (r > 0 && near(r - 1)) || near(r + 1);
            // The minority column is the drifted one; on a tie, the later one.
            if beside && (there > here || (there == here && other < c)) {
                out.push(finding(
                    r,
                    c,
                    Rule::Lane,
                    format!(
                        "this column of text starts at col {}, {there} other line(s) start it at col {}; line them up",
                        c + 1,
                        other + 1
                    ),
                ));
                break;
            }
        }
    }
    out
}

/// A box-drawing or arrow character as its one-column ASCII stand-in, for
/// the structure rules (the width rule reports the original).
fn ascii_of(ch: char) -> char {
    match ch {
        '┌' | '┐' | '└' | '┘' | '├' | '┤' | '┬' | '┴' | '┼' | '╭' | '╮' | '╯' | '╰' | '╔' | '╗'
        | '╚' | '╝' | '╠' | '╣' | '╦' | '╩' | '╬' => '+',
        '─' | '━' | '═' | '┄' | '┈' | '╌' => '-',
        '│' | '┃' | '║' | '┆' | '┊' | '╎' => '|',
        '▶' | '►' | '→' | '▸' => '>',
        '◀' | '◄' | '←' | '◂' => '<',
        '▼' | '↓' | '▾' => 'v',
        '▲' | '↑' | '▴' => '^',
        c => c,
    }
}

fn ascii_grid<S: AsRef<str>>(lines: &[S]) -> Grid {
    Grid {
        rows: lines
            .iter()
            .map(|l| l.as_ref().chars().map(ascii_of).collect())
            .collect(),
    }
}

/// True when the picture holds a box: a `+` (or box-drawing corner) with a
/// horizontal edge to its right and a vertical edge below.
pub fn has_box<S: AsRef<str>>(lines: &[S]) -> bool {
    let g = ascii_grid(lines);
    (0..g.height()).any(|r| {
        (0..g.width()).any(|c| {
            let (r, c) = (i(r), i(c));
            g.at(r, c) == '+' && g.at(r, c + 1) == '-' && matches!(g.at(r + 1, c), '|' | '+')
        })
    })
}

fn is_edge(c: char) -> bool {
    matches!(c, '|' | '+')
}

fn is_hedge(c: char) -> bool {
    matches!(c, '-' | '+' | '=')
}

/// The art rules plus the diagram rules: every `+` corner has a horizontal
/// and a vertical edge, every horizontal and vertical line ends on a box
/// edge or an arrow head, and every arrow head touches a box edge.
pub fn check_diagram<S: AsRef<str>>(lines: &[S], max_width: usize) -> Vec<Finding> {
    let mut out = check_art(lines, max_width);
    out.extend(check_lanes(lines));
    let g = ascii_grid(lines);
    corners(&g, &mut out);
    horizontals(&g, &mut out);
    verticals(&g, &mut out);
    out.sort_by_key(|f| (f.line, f.col, f.rule));
    out.dedup();
    out
}

/// Every `+` with a horizontal edge has a vertical one, and the reverse.
fn corners(g: &Grid, out: &mut Vec<Finding>) {
    let vert = |x: char| matches!(x, '|' | '+' | 'v' | '^');
    let joint = |x: char| matches!(x, '+' | '<' | '>');
    for (r, row) in g.rows.iter().enumerate() {
        for (c, _) in row.iter().enumerate().filter(|(_, ch)| **ch == '+') {
            let (rr, cc) = (i(r), i(c));
            let (left, right) = (g.at(rr, cc - 1), g.at(rr, cc + 1));
            let h = matches!(left, '-' | '=') || matches!(right, '-' | '=');
            let v = vert(g.at(rr - 1, cc)) || vert(g.at(rr + 1, cc));
            if h && !v {
                out.push(finding(r, c, Rule::Corner, "this corner has no vertical edge above or below it; close the box or line the edge up with it".into()));
            } else if v && !h && !joint(left) && !joint(right) {
                out.push(finding(
                    r,
                    c,
                    Rule::Corner,
                    "this corner has no horizontal edge left or right of it; close the box".into(),
                ));
            }
        }
    }
}

/// Every run of `-` or `=` starts and ends on a box edge or an arrow head
/// that touches one. A single `-` between non-structure is a hyphen.
fn horizontals(g: &Grid, out: &mut Vec<Finding>) {
    let structural = |x: char| matches!(x, '+' | '|' | '<' | '>');
    for (r, row) in g.rows.iter().enumerate() {
        let rr = i(r);
        let mut c = 0;
        while c < row.len() {
            if !matches!(row[c], '-' | '=') {
                c += 1;
                continue;
            }
            let s = c;
            while c < row.len() && matches!(row[c], '-' | '=') {
                c += 1;
            }
            let (si, ei) = (i(s), i(c));
            let (left, right) = (g.at(rr, si - 1), g.at(rr, ei));
            if c - s == 1 && !structural(left) && !structural(right) {
                continue;
            }
            if left.is_ascii_alphanumeric() && right.is_ascii_alphanumeric() {
                continue;
            }
            match left {
                '+' | '|' => {}
                '<' if is_edge(g.at(rr, si - 2)) => {}
                '<' => out.push(finding(
                    r,
                    s - 1,
                    Rule::Head,
                    "this arrow head does not touch a box edge; end it on '|' or '+'".into(),
                )),
                _ => out.push(finding(
                    r,
                    s,
                    Rule::OpenLine,
                    "this line starts in the open; start it on a box edge ('|' or '+')".into(),
                )),
            }
            match right {
                '+' | '|' => {}
                '>' if is_edge(g.at(rr, ei + 1)) => {}
                '>' => out.push(finding(r, c, Rule::Head, "this arrow head does not touch a box edge; end it on '|' or '+'".into())),
                _ => out.push(finding(r, c - 1, Rule::OpenLine, "this line ends in the open; end it on a box edge ('|' or '+') or an arrow head touching one".into())),
            }
        }
    }
}

/// Every run of `|` down a column starts and ends on a box edge or an arrow
/// head (`^`, `v`) that touches one.
fn verticals(g: &Grid, out: &mut Vec<Finding>) {
    for c in 0..g.width() {
        let ci = i(c);
        let mut r = 0;
        while r < g.height() {
            if g.at(i(r), ci) != '|' {
                r += 1;
                continue;
            }
            let s = r;
            while r < g.height() && g.at(i(r), ci) == '|' {
                r += 1;
            }
            let (si, ei) = (i(s), i(r));
            match g.at(si - 1, ci) {
                '+' | '-' | '=' => {}
                '^' if is_hedge(g.at(si - 2, ci)) => {}
                '^' => out.push(finding(
                    s - 1,
                    c,
                    Rule::Head,
                    "this arrow head does not touch a box edge; end it on '-' or '+'".into(),
                )),
                _ => out.push(finding(
                    s,
                    c,
                    Rule::OpenVertical,
                    "this vertical line starts in the open; start it on a box edge ('-' or '+')"
                        .into(),
                )),
            }
            match g.at(ei, ci) {
                '+' | '-' | '=' => {}
                'v' if is_hedge(g.at(ei + 1, ci)) => {}
                'v' => out.push(finding(r, c, Rule::Head, "this arrow head does not touch a box edge; end it on '-' or '+'".into())),
                _ => out.push(finding(r - 1, c, Rule::OpenVertical, "this vertical line ends in the open; end it on a box edge ('-' or '+') or an arrow head touching one".into())),
            }
        }
    }
}

/// A fenced code block of a Markdown file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    /// The file line (from 1) of the block's first content line.
    pub first_line: usize,
    /// The info string's first word, empty when there is none.
    pub lang: String,
    /// The block's lines.
    pub lines: Vec<String>,
}

/// Fenced code blocks (backticks or tildes, indented up to three spaces).
pub fn fenced_blocks(markdown: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let mut open: Option<(String, Block)> = None;
    for (n, line) in markdown.lines().enumerate() {
        let t = line.trim_start_matches(' ');
        let indent = line.len() - t.len();
        let fence: String = t.chars().take_while(|&ch| ch == '`' || ch == '~').collect();
        let is_fence = indent <= 3
            && fence.len() >= 3
            && fence
                .chars()
                .all(|ch| ch == fence.chars().next().unwrap_or('`'));
        match open.take() {
            None if is_fence => {
                let lang = t[fence.len()..]
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_owned();
                open = Some((
                    fence,
                    Block {
                        first_line: n + 2,
                        lang,
                        lines: vec![],
                    },
                ));
            }
            None => {}
            Some((f, b))
                if is_fence
                    && t.starts_with(&f)
                    && t.trim_end().len() >= f.len()
                    && t.trim_end()
                        .chars()
                        .all(|ch| ch == f.chars().next().unwrap_or('`')) =>
            {
                out.push(b);
            }
            Some((f, mut b)) => {
                b.lines.push(line.to_owned());
                open = Some((f, b));
            }
        }
    }
    out
}

/// Info strings that mark a block as a picture rather than code.
const PICTURE_LANGS: &[&str] = &["", "text", "txt", "ascii", "diagram", "plain", "plaintext"];

/// The picture blocks of a Markdown file: blocks with no language or a
/// plain-text one. Those that hold a box are diagrams and meet every rule;
/// the rest (trees, listings, screens) meet the lane rule.
pub fn picture_blocks(markdown: &str) -> Vec<Block> {
    fenced_blocks(markdown)
        .into_iter()
        .filter(|b| PICTURE_LANGS.contains(&b.lang.as_str()))
        .collect()
}

/// How `foremain ci ascii-art` reads a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Markdown: each fenced diagram block (`.md` files by default).
    Markdown,
    /// The whole file is one diagram: art rules and diagram rules.
    Diagram,
    /// The whole file is one picture: art rules only, card width.
    Card,
}

/// Every finding of one file, each line number counted in the file.
pub fn check_text(text: &str, mode: Mode) -> Vec<Finding> {
    let lines: Vec<&str> = text.lines().collect();
    match mode {
        Mode::Card => check_art(&lines, CARD_WIDTH),
        Mode::Diagram => check_diagram(&lines, DOC_WIDTH),
        Mode::Markdown => picture_blocks(text)
            .into_iter()
            .flat_map(|b| {
                let mut fs = if has_box(&b.lines) {
                    check_diagram(&b.lines, DOC_WIDTH)
                } else {
                    check_lanes(&b.lines)
                };
                fs.sort_by_key(|f| (f.line, f.col, f.rule));
                fs.into_iter().map(move |f| Finding {
                    line: f.line + b.first_line - 1,
                    ..f
                })
            })
            .collect(),
    }
}

fn walk(p: &std::path::Path, out: &mut Vec<std::path::PathBuf>) -> std::io::Result<()> {
    if p.is_dir() {
        let mut es: Vec<_> = std::fs::read_dir(p)?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .collect();
        es.sort();
        for e in es {
            let name = e.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if e.is_dir() && (name.starts_with('.') || name == "target" || name == "node_modules") {
                continue;
            }
            if e.is_dir() || e.extension().is_some_and(|x| x == "md") {
                walk(&e, out)?;
            }
        }
    } else {
        out.push(p.to_path_buf());
    }
    Ok(())
}

/// `foremain ci ascii-art [--as markdown|diagram|card] PATH...`: check every
/// diagram in the files (a directory: its `.md` files), `-` for stdin. Prints
/// `path:line:col: rule: detail` per finding; exit 1 on any finding, 2 when a
/// file cannot be read.
pub fn run_cli(paths: &[String], mode: Option<Mode>) -> std::process::ExitCode {
    use std::io::Read;
    let mut files = Vec::new();
    for p in paths {
        if p == "-" {
            files.push(std::path::PathBuf::from("-"));
        } else if let Err(e) = walk(std::path::Path::new(p), &mut files) {
            eprintln!("foremain ci ascii-art: {p}: {e}");
            return std::process::ExitCode::from(2);
        }
    }
    let (mut pictures, mut bad) = (0, 0);
    for f in &files {
        let text = if f.as_os_str() == "-" {
            let mut s = String::new();
            if let Err(e) = std::io::stdin().read_to_string(&mut s) {
                eprintln!("foremain ci ascii-art: stdin: {e}");
                return std::process::ExitCode::from(2);
            }
            s
        } else {
            match std::fs::read_to_string(f) {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("foremain ci ascii-art: {}: {e}", f.display());
                    return std::process::ExitCode::from(2);
                }
            }
        };
        let m = mode.unwrap_or(if f.extension().is_some_and(|x| x == "md") {
            Mode::Markdown
        } else {
            Mode::Diagram
        });
        pictures += if m == Mode::Markdown {
            picture_blocks(&text).len()
        } else {
            1
        };
        for x in check_text(&text, m) {
            bad += 1;
            println!(
                "{}:{}:{}: {}: {}",
                f.display(),
                x.line,
                x.col,
                x.rule.name(),
                x.detail
            );
        }
    }
    if bad == 0 {
        println!(
            "ascii-art: {pictures} picture(s) in {} file(s), no findings",
            files.len()
        );
        std::process::ExitCode::SUCCESS
    } else {
        println!("ascii-art: FAILED, {bad} finding(s) in {pictures} picture(s)");
        std::process::ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(fs: &[Finding]) -> Vec<Rule> {
        let mut v: Vec<Rule> = fs.iter().map(|f| f.rule).collect();
        v.dedup();
        v
    }

    #[test]
    fn the_casimir_card_as_it_shipped_fails_on_width_drift_and_labels() {
        let art = [
            "  ~~~~~~~~~ ║ ~ ~ ║ ~~~~~~~~~",
            "  ~~~~~~~~~ ║ ~ ~ ║ ~~~~~~~~~",
            "   all modes ║fewer║ all modes",
            "         →→ ║     ║ ←←",
            "   vacuum pushes the plates together",
        ];
        let f = check_art(&art, CARD_WIDTH);
        let r = rules(&f);
        assert!(r.contains(&Rule::Width), "{f:?}");
        assert!(r.contains(&Rule::Drift), "{f:?}");
        assert!(r.contains(&Rule::LabelTouch), "{f:?}");
        let drift = f.iter().find(|x| x.rule == Rule::Drift).unwrap();
        assert_eq!((drift.line, drift.col), (3, 14));
    }

    #[test]
    fn the_casimir_card_redrawn_passes() {
        let art = [
            "  ~~~~~~~~~ |  ~  | ~~~~~~~~~",
            "  ~~~~~~~~~ |  ~  | ~~~~~~~~~",
            "  ~~~~~~~~~ |  ~  | ~~~~~~~~~",
            "   all modes  few   all modes",
            "         --> |   | <--",
            "   vacuum pushes the plates together",
        ];
        assert_eq!(check_art(&art, CARD_WIDTH), vec![]);
    }

    #[test]
    fn width_tab_trailing_and_too_wide() {
        let f = check_art(&["a\tb", "ok  ", "日本", &"x".repeat(57)], CARD_WIDTH);
        assert_eq!(
            rules(&f),
            vec![Rule::Tab, Rule::Trailing, Rule::Width, Rule::TooWide]
        );
        assert!(width_problem('a').is_none());
        assert!(width_problem('─').unwrap().contains("U+2500"));
        assert!(width_problem('·').is_some(), "ambiguous width");
        assert!(
            width_problem('λ').is_some(),
            "Greek is East Asian Ambiguous"
        );
    }

    #[test]
    fn a_word_in_a_stroke_column_is_refused() {
        let f = check_art(&["  |", " ab", "  |"], CARD_WIDTH);
        assert!(rules(&f).contains(&Rule::LabelCross), "{f:?}");
    }

    #[test]
    fn single_letters_and_spaced_words_beside_strokes_pass() {
        assert_eq!(
            check_art(&["|o o|", "| x |", "", "| ab |"], CARD_WIDTH),
            vec![]
        );
    }

    const GOOD: &[&str] = &[
        "+--------+      +--------+",
        "| client |----->| server |",
        "+--------+      +--------+",
        "                    |",
        "                    v",
        "               +--------+",
        "               |  disk  |",
        "               +--------+",
    ];

    #[test]
    fn a_good_diagram_passes() {
        assert!(has_box(GOOD));
        assert_eq!(check_diagram(GOOD, DOC_WIDTH), vec![]);
    }

    #[test]
    fn a_box_with_a_drifted_side_fails() {
        let d = ["+------+", "| a    |", "| b     |", "+------+"];
        let f = check_diagram(&d, DOC_WIDTH);
        assert!(rules(&f).contains(&Rule::OpenVertical), "{f:?}");
    }

    #[test]
    fn an_arrow_into_nothing_and_a_label_on_a_line_fail() {
        let d = [
            "+---+          +---+",
            "| a |-- sends ->| b |",
            "+---+          +---+",
            "+---+",
            "| c |--->  d",
            "+---+",
        ];
        let f = check_diagram(&d, DOC_WIDTH);
        let r = rules(&f);
        assert!(r.contains(&Rule::OpenLine), "{f:?}");
        assert!(r.contains(&Rule::Head), "{f:?}");
    }

    #[test]
    fn an_unclosed_box_fails() {
        let d = ["+----+", "|  a |", "+----"];
        let f = check_diagram(&d, DOC_WIDTH);
        assert!(!f.is_empty(), "{f:?}");
    }

    #[test]
    fn box_drawing_diagrams_fail_width_and_still_get_structure_checks() {
        let d = ["┌───┐", "│ a │──▶", "└───┘"];
        let f = check_diagram(&d, DOC_WIDTH);
        let r = rules(&f);
        assert!(r.contains(&Rule::Width) && r.contains(&Rule::Head), "{f:?}");
    }

    #[test]
    fn a_column_of_text_one_off_is_lane_drift() {
        let tree = [
            "repo/",
            "  Cargo.toml      workspace",
            "  crates/         the crates",
            "  docs/          design",
            "  skills/         skills",
        ];
        let f = check_lanes(&tree);
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!((f[0].line, f[0].col, f[0].rule), (4, 18, Rule::Lane));
        let right_aligned = ["job a    5m", "job b   20s", "job c    1m"];
        assert_eq!(check_lanes(&right_aligned), vec![]);
    }

    #[test]
    fn fenced_blocks_and_which_are_diagrams() {
        let md =
            "x\n```\n+--+\n|  |\n+--+\n```\n```sh\n+--+\n|  |\n+--+\n```\n~~~text\nno box\n~~~\n";
        let all = fenced_blocks(md);
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].first_line, 3);
        assert_eq!(all[1].lang, "sh");
        let d = picture_blocks(md);
        assert_eq!(d.len(), 2);
        assert!(has_box(&d[0].lines) && !has_box(&d[1].lines));
    }
}
