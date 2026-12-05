//! The canonical YAML form of foremAIn's records.
//!
//! Track records are written today by the `work` tool through Go's
//! `gopkg.in/yaml.v3` encoder with a two-space indent. A record foremAIn
//! rewrites must come out byte-identical to what that tool writes, so this
//! module is a port of the parts of that encoder records use: block mappings
//! and sequences, empty flow collections, and the scalar style rules (plain,
//! single-quoted, double-quoted, literal block) including the quoting of
//! strings that a YAML reader would take for another type.
//!
//! Parsing is done by `serde_norway` (see [`crate::track`]); this module only
//! writes. No I/O.

/// A YAML node to write.
#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    /// A string. Its style follows the encoder's rules for Go strings: plain
    /// when a reader would read it back as the same string, double-quoted
    /// when it would read as another type, a literal block when it has a
    /// line break.
    Str(String),
    /// A scalar that is not a string (a timestamp, number, boolean or null),
    /// written plain as given.
    Plain(String),
    /// A sequence: block style, or `[]` when empty.
    Seq(Vec<Node>),
    /// A mapping in insertion order: block style, or `{}` when empty.
    Map(Vec<(Node, Node)>),
}

impl Node {
    /// A string node.
    pub fn str(s: impl Into<String>) -> Self {
        Node::Str(s.into())
    }
}

/// Write one document holding `root`, exactly as the Go encoder with a
/// two-space indent writes it.
pub fn to_string(root: &Node) -> String {
    let mut e = Emitter {
        out: String::new(),
        column: 0,
        indent: -1,
        indents: Vec::new(),
        flow_level: 0,
        whitespace: true,
        indention: true,
    };
    e.node(root, Ctx::NODE, Parent::Root);
    // Document end (implicit). The Go encoder clears its "open ended" flag
    // before the stream end, so a document never ends with `...`.
    e.write_indent();
    e.out
}

const BEST_INDENT: i64 = 2;
/// The longest key, in bytes, written as a simple `key: value` key.
const SIMPLE_KEY_MAX: usize = 128;

#[derive(Clone, Copy)]
struct Ctx {
    simple_key: bool,
}

impl Ctx {
    const NODE: Ctx = Ctx { simple_key: false };
    const KEY: Ctx = Ctx { simple_key: true };
}

/// The emitter state that the parent pushed before this node: only "inside a
/// block sequence item" changes how indentation grows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Parent {
    Root,
    SeqItem,
    Other,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Style {
    Plain,
    Single,
    Double,
    Literal,
}

/// The encoder's scalar analysis; the field names follow the Go source so the
/// port can be read against it line by line.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Analysis {
    multiline: bool,
    flow_plain_allowed: bool,
    block_plain_allowed: bool,
    single_quoted_allowed: bool,
    block_allowed: bool,
}

struct Emitter {
    out: String,
    column: usize,
    indent: i64,
    indents: Vec<i64>,
    flow_level: usize,
    whitespace: bool,
    indention: bool,
}

impl Emitter {
    fn put(&mut self, c: char) {
        self.out.push(c);
        self.column += 1;
    }

    fn put_break(&mut self) {
        self.out.push('\n');
        self.column = 0;
        self.indention = true;
    }

    /// Write one character that is a line break.
    fn write_break(&mut self, c: char) {
        if c == '\n' {
            self.put_break();
        } else {
            self.out.push(c);
            self.column = 0;
            self.indention = true;
        }
    }

    fn write_indent(&mut self) {
        let indent = usize::try_from(self.indent.max(0)).unwrap_or(0);
        if !self.indention || self.column > indent || (self.column == indent && !self.whitespace) {
            self.put_break();
        }
        while self.column < indent {
            self.put(' ');
        }
        self.whitespace = true;
    }

    fn indicator(&mut self, ind: &str, need_ws: bool, is_ws: bool, is_indention: bool) {
        if need_ws && !self.whitespace {
            self.put(' ');
        }
        for c in ind.chars() {
            self.put(c);
        }
        self.whitespace = is_ws;
        self.indention = self.indention && is_indention;
    }

    fn increase_indent(&mut self, flow: bool, parent: Parent) {
        self.indents.push(self.indent);
        if self.indent < 0 {
            self.indent = if flow { BEST_INDENT } else { 0 };
        } else if parent == Parent::SeqItem {
            self.indent += 2;
        } else {
            self.indent = BEST_INDENT * ((self.indent + BEST_INDENT) / BEST_INDENT);
        }
    }

    fn pop_indent(&mut self) {
        self.indent = self.indents.pop().unwrap_or(-1);
    }

    fn node(&mut self, n: &Node, ctx: Ctx, parent: Parent) {
        match n {
            Node::Str(s) => {
                let style = if s.contains('\n') {
                    if self.flow_level > 0 {
                        Style::Double
                    } else {
                        Style::Literal
                    }
                } else if plain_reads_back_as_string(s) {
                    Style::Plain
                } else {
                    Style::Double
                };
                self.scalar(s, style, ctx, parent);
            }
            Node::Plain(s) => self.scalar(s, Style::Plain, ctx, parent),
            Node::Seq(items) if items.is_empty() => self.empty_flow('[', ']', parent),
            Node::Map(items) if items.is_empty() => self.empty_flow('{', '}', parent),
            Node::Seq(items) => {
                self.increase_indent(false, parent);
                for item in items {
                    self.write_indent();
                    self.indicator("-", true, false, true);
                    self.node(item, Ctx::NODE, Parent::SeqItem);
                }
                self.pop_indent();
            }
            Node::Map(items) => {
                self.increase_indent(false, parent);
                for (k, v) in items {
                    self.write_indent();
                    if is_simple_key(k) {
                        self.node(k, Ctx::KEY, Parent::Other);
                        self.indicator(":", false, false, false);
                    } else {
                        self.indicator("?", true, false, true);
                        self.node(k, Ctx::NODE, Parent::Other);
                        self.write_indent();
                        self.indicator(":", true, false, true);
                    }
                    self.node(v, Ctx::NODE, Parent::Other);
                }
                self.pop_indent();
            }
        }
    }

    fn empty_flow(&mut self, open: char, close: char, parent: Parent) {
        self.indicator(&open.to_string(), true, true, false);
        self.increase_indent(true, parent);
        self.flow_level += 1;
        self.flow_level -= 1;
        self.pop_indent();
        if self.column == 0 {
            self.write_indent();
        }
        self.indicator(&close.to_string(), false, false, false);
    }

    fn scalar(&mut self, value: &str, requested: Style, ctx: Ctx, parent: Parent) {
        let a = analyze(value);
        let mut style = requested;
        if ctx.simple_key && a.multiline {
            style = Style::Double;
        }
        if style == Style::Plain {
            if (self.flow_level > 0 && !a.flow_plain_allowed)
                || (self.flow_level == 0 && !a.block_plain_allowed)
            {
                style = Style::Single;
            }
            if value.is_empty() && (self.flow_level > 0 || ctx.simple_key) {
                style = Style::Single;
            }
        }
        if style == Style::Single && !a.single_quoted_allowed {
            style = Style::Double;
        }
        if style == Style::Literal && (!a.block_allowed || self.flow_level > 0 || ctx.simple_key) {
            style = Style::Double;
        }
        self.increase_indent(true, parent);
        match style {
            Style::Plain => self.write_plain(value),
            Style::Single => self.write_single(value),
            Style::Double => self.write_double(value),
            Style::Literal => self.write_literal(value),
        }
        self.pop_indent();
    }

    fn write_plain(&mut self, value: &str) {
        if !value.is_empty() && !self.whitespace {
            self.put(' ');
        }
        let mut breaks = false;
        for c in value.chars() {
            if c == ' ' {
                self.put(c);
            } else if is_break(c) {
                if !breaks && c == '\n' {
                    self.put_break();
                }
                self.write_break(c);
                breaks = true;
            } else {
                if breaks {
                    self.write_indent();
                }
                self.put(c);
                self.indention = false;
                breaks = false;
            }
        }
        if !value.is_empty() {
            self.whitespace = false;
        }
        self.indention = false;
    }

    fn write_single(&mut self, value: &str) {
        self.indicator("'", true, false, false);
        let mut breaks = false;
        for c in value.chars() {
            if c == ' ' {
                self.put(c);
            } else if is_break(c) {
                if !breaks && c == '\n' {
                    self.put_break();
                }
                self.write_break(c);
                breaks = true;
            } else {
                if breaks {
                    self.write_indent();
                }
                if c == '\'' {
                    self.put('\'');
                }
                self.put(c);
                self.indention = false;
                breaks = false;
            }
        }
        self.indicator("'", false, false, false);
        self.whitespace = false;
        self.indention = false;
    }

    fn write_double(&mut self, value: &str) {
        self.indicator("\"", true, false, false);
        // The Go encoder's byte-order-mark test looks at the start of the
        // value, not the current character: a value that starts with U+FEFF
        // has every character escaped.
        let bom = value.starts_with('\u{feff}');
        for c in value.chars() {
            if bom || !is_printable(c) || is_break(c) || c == '"' || c == '\\' {
                self.put('\\');
                let esc = match c {
                    '\0' => Some('0'),
                    '\u{07}' => Some('a'),
                    '\u{08}' => Some('b'),
                    '\t' => Some('t'),
                    '\n' => Some('n'),
                    '\u{0b}' => Some('v'),
                    '\u{0c}' => Some('f'),
                    '\r' => Some('r'),
                    '\u{1b}' => Some('e'),
                    '"' => Some('"'),
                    '\\' => Some('\\'),
                    '\u{85}' => Some('N'),
                    '\u{a0}' => Some('_'),
                    '\u{2028}' => Some('L'),
                    '\u{2029}' => Some('P'),
                    _ => None,
                };
                if let Some(e) = esc {
                    self.put(e);
                } else {
                    let v = u32::from(c);
                    let (letter, width) = if v <= 0xFF {
                        ('x', 2)
                    } else if v <= 0xFFFF {
                        ('u', 4)
                    } else {
                        ('U', 8)
                    };
                    self.put(letter);
                    for d in format!("{v:0width$X}").chars() {
                        self.put(d);
                    }
                }
            } else {
                self.put(c);
            }
        }
        self.indicator("\"", false, false, false);
        self.whitespace = false;
        self.indention = false;
    }

    fn write_literal(&mut self, value: &str) {
        self.indicator("|", true, false, false);
        // Block scalar hints: an indentation indicator when the text starts
        // with a space or a break, and the chomping indicator.
        if let Some(first) = value.chars().next()
            && (first == ' ' || is_break(first))
        {
            self.indicator(&BEST_INDENT.to_string(), false, false, false);
        }
        let mut rev = value.chars().rev();
        let chomp = match (rev.next(), rev.next()) {
            (None, _) => Some('-'),
            (Some(last), _) if !is_break(last) => Some('-'),
            (Some(_), None) => Some('+'),
            (Some(_), Some(prev)) if is_break(prev) => Some('+'),
            _ => None,
        };
        if let Some(c) = chomp {
            self.indicator(&c.to_string(), false, false, false);
        }
        self.whitespace = true;
        let mut breaks = true;
        for c in value.chars() {
            if is_break(c) {
                self.write_break(c);
                breaks = true;
            } else {
                if breaks {
                    self.write_indent();
                }
                self.put(c);
                self.indention = false;
                breaks = false;
            }
        }
    }
}

fn is_simple_key(k: &Node) -> bool {
    match k {
        Node::Str(s) | Node::Plain(s) => !analyze(s).multiline && s.len() <= SIMPLE_KEY_MAX,
        Node::Seq(v) => v.is_empty(),
        Node::Map(v) => v.is_empty(),
    }
}

fn is_break(c: char) -> bool {
    matches!(c, '\r' | '\n' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

fn is_blank(c: char) -> bool {
    c == ' ' || c == '\t'
}

/// Characters the encoder writes unescaped (it runs with unicode output on).
fn is_printable(c: char) -> bool {
    let v = u32::from(c);
    v == 0x0A
        || (0x20..=0x7E).contains(&v)
        || (0xA0..=0xD7FF).contains(&v)
        || ((0xE000..=0xFFFD).contains(&v) && v != 0xFEFF)
}

/// Port of the encoder's scalar analysis: which styles can carry `value`.
/// Kept as one function, in the Go source's order, so it can be checked
/// against it.
#[allow(clippy::too_many_lines)]
fn analyze(value: &str) -> Analysis {
    if value.is_empty() {
        return Analysis {
            multiline: false,
            flow_plain_allowed: false,
            block_plain_allowed: true,
            single_quoted_allowed: true,
            block_allowed: false,
        };
    }
    let mut block_indicators = false;
    let mut flow_indicators = false;
    let mut line_breaks = false;
    let mut special_characters = false;
    let mut tab_characters = false;
    let mut leading_space = false;
    let mut leading_break = false;
    let mut trailing_space = false;
    let mut trailing_break = false;
    let mut break_space = false;
    let mut space_break = false;
    let mut previous_space = false;
    let mut previous_break = false;

    if value.starts_with("---") || value.starts_with("...") {
        block_indicators = true;
        flow_indicators = true;
    }
    let chars: Vec<char> = value.chars().collect();
    let mut preceded_by_whitespace = true;
    for (i, &c) in chars.iter().enumerate() {
        let followed_by_whitespace = chars.get(i + 1).is_none_or(|&n| is_blank(n));
        if i == 0 {
            match c {
                '#' | ',' | '[' | ']' | '{' | '}' | '&' | '*' | '!' | '|' | '>' | '\'' | '"'
                | '%' | '@' | '`' => {
                    flow_indicators = true;
                    block_indicators = true;
                }
                '?' | ':' => {
                    flow_indicators = true;
                    if followed_by_whitespace {
                        block_indicators = true;
                    }
                }
                '-' if followed_by_whitespace => {
                    flow_indicators = true;
                    block_indicators = true;
                }
                _ => {}
            }
        } else {
            match c {
                ',' | '?' | '[' | ']' | '{' | '}' => flow_indicators = true,
                ':' => {
                    flow_indicators = true;
                    if followed_by_whitespace {
                        block_indicators = true;
                    }
                }
                '#' if preceded_by_whitespace => {
                    flow_indicators = true;
                    block_indicators = true;
                }
                _ => {}
            }
        }
        if c == '\t' {
            tab_characters = true;
        } else if !is_printable(c) {
            special_characters = true;
        }
        let last = i + 1 == chars.len();
        if c == ' ' {
            if i == 0 {
                leading_space = true;
            }
            if last {
                trailing_space = true;
            }
            if previous_break {
                break_space = true;
            }
            previous_space = true;
            previous_break = false;
        } else if is_break(c) {
            line_breaks = true;
            if i == 0 {
                leading_break = true;
            }
            if last {
                trailing_break = true;
            }
            if previous_space {
                space_break = true;
            }
            previous_space = false;
            previous_break = true;
        } else {
            previous_space = false;
            previous_break = false;
        }
        preceded_by_whitespace = is_blank(c) || is_break(c) || c == '\0';
    }

    let mut a = Analysis {
        multiline: line_breaks,
        flow_plain_allowed: true,
        block_plain_allowed: true,
        single_quoted_allowed: true,
        block_allowed: true,
    };
    if leading_space || leading_break || trailing_space || trailing_break {
        a.flow_plain_allowed = false;
        a.block_plain_allowed = false;
    }
    if trailing_space {
        a.block_allowed = false;
    }
    if break_space {
        a.flow_plain_allowed = false;
        a.block_plain_allowed = false;
        a.single_quoted_allowed = false;
    }
    if space_break || tab_characters || special_characters {
        a.flow_plain_allowed = false;
        a.block_plain_allowed = false;
        a.single_quoted_allowed = false;
    }
    if space_break || special_characters {
        a.block_allowed = false;
    }
    if line_breaks {
        a.flow_plain_allowed = false;
        a.block_plain_allowed = false;
    }
    if flow_indicators {
        a.flow_plain_allowed = false;
    }
    if block_indicators {
        a.block_plain_allowed = false;
    }
    a
}

/// True when `s`, written plain, reads back as the string `s`: it does not
/// resolve to null, a boolean, a number or a timestamp, and it is not a
/// YAML 1.1 boolean or base-60 number that older readers would convert.
pub fn plain_reads_back_as_string(s: &str) -> bool {
    resolves_to_string(s) && !is_base60_float(s) && !is_old_bool(s)
}

fn is_old_bool(s: &str) -> bool {
    matches!(
        s,
        "y" | "Y"
            | "yes"
            | "Yes"
            | "YES"
            | "on"
            | "On"
            | "ON"
            | "n"
            | "N"
            | "no"
            | "No"
            | "NO"
            | "off"
            | "Off"
            | "OFF"
    )
}

/// `^[-+]?[0-9][0-9_]*(?::[0-5]?[0-9])+(?:\.[0-9_]*)?$`
fn is_base60_float(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = 0;
    if matches!(b.first(), Some(b'+' | b'-')) {
        i += 1;
    }
    if !b.get(i).is_some_and(u8::is_ascii_digit) {
        return false;
    }
    i += 1;
    while b.get(i).is_some_and(|c| c.is_ascii_digit() || *c == b'_') {
        i += 1;
    }
    let mut groups = 0;
    while b.get(i) == Some(&b':') {
        i += 1;
        // [0-5]?[0-9]
        let d1 = b.get(i).copied();
        let d2 = b.get(i + 1).copied();
        match (d1, d2) {
            (Some(b'0'..=b'5'), Some(b'0'..=b'9')) => i += 2,
            (Some(b'0'..=b'9'), _) => i += 1,
            _ => return false,
        }
        groups += 1;
    }
    if groups == 0 {
        return false;
    }
    if b.get(i) == Some(&b'.') {
        i += 1;
        while b.get(i).is_some_and(|c| c.is_ascii_digit() || *c == b'_') {
            i += 1;
        }
    }
    i == b.len()
}

/// Port of the decoder's resolution of an untagged plain scalar: false when
/// it would read as null, a boolean, a number, a timestamp or a merge key.
fn resolves_to_string(s: &str) -> bool {
    let Some(&first) = s.as_bytes().first() else {
        return false; // the empty scalar is null
    };
    let hint = match first {
        b'+' | b'-' => b'S',
        b'0'..=b'9' => b'D',
        b'y' | b'Y' | b'n' | b'N' | b't' | b'T' | b'f' | b'F' | b'o' | b'O' | b'~' => b'M',
        b'.' => b'.',
        _ => return true,
    };
    if matches!(
        s,
        "true"
            | "True"
            | "TRUE"
            | "false"
            | "False"
            | "FALSE"
            | "~"
            | "null"
            | "Null"
            | "NULL"
            | ".nan"
            | ".NaN"
            | ".NAN"
            | ".inf"
            | ".Inf"
            | ".INF"
            | "+.inf"
            | "+.Inf"
            | "+.INF"
            | "-.inf"
            | "-.Inf"
            | "-.INF"
            | "<<"
    ) {
        return false;
    }
    match hint {
        b'.' => go_parse_float(s).is_none(),
        b'D' | b'S' => {
            if crate::time::Timestamp::parse(s).is_some() {
                return false;
            }
            let plain: String = s.chars().filter(|&c| c != '_').collect();
            if go_parse_int(&plain) || go_parse_uint(&plain) {
                return false;
            }
            if is_yaml_style_float(&plain) && go_parse_float(&plain).is_some() {
                return false;
            }
            true
        }
        _ => true,
    }
}

/// `^[-+]?(\.[0-9]+|[0-9]+(\.[0-9]*)?)([eE][-+]?[0-9]+)?$`
fn is_yaml_style_float(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = 0;
    if matches!(b.first(), Some(b'+' | b'-')) {
        i += 1;
    }
    let digits = |i: &mut usize| {
        let start = *i;
        while b.get(*i).is_some_and(u8::is_ascii_digit) {
            *i += 1;
        }
        *i - start
    };
    if b.get(i) == Some(&b'.') {
        i += 1;
        if digits(&mut i) == 0 {
            return false;
        }
    } else {
        if digits(&mut i) == 0 {
            return false;
        }
        if b.get(i) == Some(&b'.') {
            i += 1;
            digits(&mut i);
        }
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(b.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        if digits(&mut i) == 0 {
            return false;
        }
    }
    i == b.len()
}

/// Go's `strconv.ParseUint(s, 0, 64)` succeeds.
fn go_parse_uint(s: &str) -> bool {
    go_base0_magnitude(s).is_some()
}

/// Go's `strconv.ParseInt(s, 0, 64)` succeeds.
fn go_parse_int(s: &str) -> bool {
    let (neg, rest) = match s.as_bytes().first() {
        Some(b'+') => (false, &s[1..]),
        Some(b'-') => (true, &s[1..]),
        _ => (false, s),
    };
    match go_base0_magnitude(rest) {
        Some(m) if neg => m <= 1u64 << 63,
        Some(m) => m < 1u64 << 63,
        None => false,
    }
}

/// The value of an unsigned Go base-0 integer literal (prefixes `0b`, `0o`,
/// `0x`, or a leading `0` for octal), without underscores; `None` when it is
/// not one or overflows 64 bits.
fn go_base0_magnitude(s: &str) -> Option<u64> {
    if s.is_empty() {
        return None;
    }
    let b = s.as_bytes();
    let (base, digits) = if b[0] == b'0' {
        match b.get(1).map(u8::to_ascii_lowercase) {
            Some(b'b') if b.len() >= 3 => (2, &s[2..]),
            Some(b'o') if b.len() >= 3 => (8, &s[2..]),
            Some(b'x') if b.len() >= 3 => (16, &s[2..]),
            _ => (8, &s[1..]),
        }
    } else {
        (10, s)
    };
    let mut v: u64 = 0;
    for c in digits.chars() {
        let d = c.to_digit(base)?;
        v = v.checked_mul(u64::from(base))?.checked_add(u64::from(d))?;
    }
    Some(v)
}

/// Go's `strconv.ParseFloat(s, 64)` for the forms that reach it here
/// (decimal, optionally signed, optionally with underscores between digits).
/// `None` on a syntax error or an overflow to infinity, as Go reports both
/// as errors.
fn go_parse_float(s: &str) -> Option<f64> {
    if !go_underscore_ok(s) {
        return None;
    }
    let cleaned: String = s.chars().filter(|&c| c != '_').collect();
    let b = cleaned.as_bytes();
    // Decimal syntax: [+-] (digits [. digits?] | . digits) ([eE] [+-] digits)?
    let mut i = 0;
    if matches!(b.first(), Some(b'+' | b'-')) {
        i += 1;
    }
    let mut saw_digits = false;
    while b.get(i).is_some_and(u8::is_ascii_digit) {
        i += 1;
        saw_digits = true;
    }
    if b.get(i) == Some(&b'.') {
        i += 1;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
            saw_digits = true;
        }
    }
    if !saw_digits {
        return None;
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(b.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let start = i;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if i == start {
            return None;
        }
    }
    if i != b.len() {
        return None;
    }
    let v: f64 = cleaned.parse().ok()?;
    v.is_finite().then_some(v)
}

/// Go's rule: an underscore must sit between digits.
fn go_underscore_ok(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = usize::from(matches!(b.first(), Some(b'+' | b'-')));
    let mut saw = b'^';
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_digit() {
            saw = b'0';
        } else if c == b'_' {
            if saw != b'0' {
                return false;
            }
            saw = b'_';
        } else {
            if saw == b'_' {
                return false;
            }
            saw = b'!';
        }
        i += 1;
    }
    saw != b'_'
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(pairs: &[(&str, Node)]) -> String {
        to_string(&Node::Map(
            pairs
                .iter()
                .map(|(k, v)| (Node::str(*k), v.clone()))
                .collect(),
        ))
    }

    #[test]
    fn strings_that_read_as_other_types_are_double_quoted() {
        for s in [
            "",
            "true",
            "yes",
            "No",
            "~",
            "null",
            "12345678",
            "540e12",
            "0x1f",
            "0o17",
            "1_000",
            "2026-05-21",
            "1:20",
            ".5",
            "+1",
            ".inf",
            "-0b101",
        ] {
            assert_eq!(
                doc(&[("k", Node::str(s))]),
                format!("k: \"{s}\"\n"),
                "{s:?}"
            );
        }
    }

    #[test]
    fn plain_strings_stay_plain() {
        for s in [
            "deadbeef",
            "2h",
            "2-3h",
            "active",
            "track/foo",
            "1e400",
            "Infinity",
            "-",
            "a b",
            "1.2.3",
            "0x",
            "e5",
        ] {
            let want = if s == "-" {
                "k: '-'\n".to_owned()
            } else {
                format!("k: {s}\n")
            };
            assert_eq!(doc(&[("k", Node::str(s))]), want, "{s:?}");
        }
    }

    #[test]
    fn indicators_force_single_quotes() {
        assert_eq!(doc(&[("k", Node::str("a: b"))]), "k: 'a: b'\n");
        assert_eq!(doc(&[("k", Node::str("it's: x"))]), "k: 'it''s: x'\n");
        assert_eq!(doc(&[("k", Node::str("# x"))]), "k: '# x'\n");
        assert_eq!(doc(&[("k", Node::str(" lead"))]), "k: ' lead'\n");
    }

    #[test]
    fn line_breaks_become_literal_blocks_with_chomping() {
        assert_eq!(doc(&[("k", Node::str("a\nb"))]), "k: |-\n  a\n  b\n");
        assert_eq!(doc(&[("k", Node::str("a\nb\n"))]), "k: |\n  a\n  b\n");
        assert_eq!(
            doc(&[("k", Node::str("a\n\n")), ("z", Node::str("x"))]),
            "k: |+\n  a\n\nz: x\n"
        );
        assert_eq!(doc(&[("k", Node::str("a\n\n"))]), "k: |+\n  a\n\n");
        assert_eq!(doc(&[("k", Node::str(" a\nb"))]), "k: |2-\n   a\n  b\n");
        assert_eq!(doc(&[("k", Node::str("a \nb"))]), "k: \"a \\nb\"\n");
    }

    #[test]
    fn sequences_are_indented_under_their_key() {
        let seq = Node::Seq(vec![Node::str("one"), Node::str("two")]);
        assert_eq!(doc(&[("scope", seq)]), "scope:\n  - one\n  - two\n");
        assert_eq!(doc(&[("e", Node::Seq(vec![]))]), "e: []\n");
        assert_eq!(doc(&[("e", Node::Map(vec![]))]), "e: {}\n");
        let entry = Node::Map(vec![
            (Node::str("commit"), Node::str("abc")),
            (Node::str("note"), Node::str("x")),
        ]);
        assert_eq!(
            doc(&[("swept", Node::Seq(vec![entry]))]),
            "swept:\n  - commit: abc\n    note: x\n"
        );
    }

    #[test]
    fn special_characters_are_escaped() {
        assert_eq!(doc(&[("k", Node::str("a\tb"))]), "k: \"a\\tb\"\n");
        assert_eq!(
            doc(&[("k", Node::str("\u{1F600}"))]),
            "k: \"\\U0001F600\"\n"
        );
        assert_eq!(doc(&[("k", Node::str("caf\u{e9}"))]), "k: caf\u{e9}\n");
        assert_eq!(doc(&[("k", Node::str("a\u{0}"))]), "k: \"a\\0\"\n");
    }
}
