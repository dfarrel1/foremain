//! Card codes, the fun deal and the card faces, shared by lens and
//! `foremain fun` (design 8.1, 12; phase 7).
//!
//! Ported from today's lens `register.tsx` (card codes, its deal and deck
//! odds, the card faces) and today's `fun` (flashcard withholding). Deck
//! kinds are generic (design 13.6, L6): `mind` (real quotations with a
//! picture), `fresh` (made on demand by a model, lens only), `custom`
//! (named cards with stats, the shape today's private deck used) and `card`
//! (flashcards that name the doc they were checked against). Randomness comes
//! in as numbers in `[0, 1)`: each draw says how many it used, so a caller
//! (and the parity vectors) supply the same stream to both implementations.

use crate::js::{self, Json};
use crate::js_obj;

/// Deck kinds in their fixed order: odds walk the decks in this order.
pub const DECKS: [&str; 4] = ["mind", "fresh", "custom", "card"];

/// Default odds: mind 4, fresh 1, custom 1, card 1.
pub const DEFAULT_WEIGHTS: [(&str, f64); 4] = [
    ("mind", 4.0),
    ("fresh", 1.0),
    ("custom", 1.0),
    ("card", 1.0),
];

/// Every fun card says how to stop them.
pub const OFF_HINT: &str = " · /nofun stops these";

/// Card face width for wrapped text.
pub const ARTW: usize = 56;

/// lens's `codeOf`: a card's two-character code (36 x 36), from a 31-hash of
/// its id's UTF-16 units.
pub fn code_of(id: &str) -> String {
    let mut h: u32 = 0;
    for ch in id.chars() {
        // `charCodeAt(0)` of a code point: its first UTF-16 unit.
        let mut b = [0u16; 2];
        let unit = ch.encode_utf16(&mut b)[0];
        h = h.wrapping_mul(31).wrapping_add(u32::from(unit));
    }
    let n = h % 1296;
    let digit = |d: u32| char::from_digit(d, 36).unwrap_or('0');
    if n < 36 {
        format!("0{}", digit(n))
    } else {
        format!("{}{}", digit(n / 36), digit(n % 36))
    }
}

/// lens's `byCode`: the card whose code is `code`, else, for a code of digits
/// up to 9, the n-th card from the end. Returns the index into `ids`.
pub fn by_code(ids: &[String], code: &str) -> Option<usize> {
    let want = code.to_lowercase();
    if let Some(i) = ids.iter().position(|id| code_of(id) == want) {
        return Some(i);
    }
    if !want.is_empty() && want.bytes().all(|b| b.is_ascii_digit()) {
        let n: f64 = want.parse().ok()?;
        if n <= 9.0 {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let n = n as usize;
            return ids.len().checked_sub(n).filter(|&i| i < ids.len());
        }
    }
    None
}

/// The random numbers a draw consumes.
#[derive(Debug)]
pub struct Rand<'a> {
    xs: &'a [f64],
    /// How many were used.
    pub used: usize,
}

impl<'a> Rand<'a> {
    /// A stream over `xs`.
    pub fn new(xs: &'a [f64]) -> Rand<'a> {
        Rand { xs, used: 0 }
    }

    /// The next number, or `None` when the stream ran out.
    pub fn take(&mut self) -> Option<f64> {
        let x = *self.xs.get(self.used)?;
        self.used += 1;
        Some(x)
    }
}

/// A deck's deal: the shuffled order still to be shown, and the deck size it
/// was shuffled for. Shared by lens and `foremain fun` (`deal.json`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deal {
    /// Deck size when shuffled.
    pub n: usize,
    /// Indices not yet shown; the next is the last.
    pub order: Vec<usize>,
}

impl Deal {
    /// Read one deck's deal from its JSON (`{"n":..,"order":[..]}`).
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub fn from_json(v: Option<&Json>) -> Option<Deal> {
        let v = v?;
        let n = match v.get("n") {
            Some(Json::Num(n)) if *n >= 0.0 && n.fract() == 0.0 => *n as usize,
            _ => {
                return Some(Deal {
                    n: usize::MAX,
                    order: vec![],
                });
            }
        };
        let order = v
            .get("order")
            .and_then(Json::as_array)
            .unwrap_or(&[])
            .iter()
            .filter_map(|x| match x {
                Json::Num(i) if *i >= 0.0 && i.fract() == 0.0 => Some(*i as usize),
                _ => None,
            })
            .collect();
        Some(Deal { n, order })
    }

    /// The deal as JSON.
    #[allow(clippy::cast_precision_loss)]
    pub fn json(&self) -> Json {
        js_obj! {
            "n" => self.n as f64,
            "order" => Json::Arr(self.order.iter().map(|&i| Json::Num(i as f64)).collect()),
        }
    }
}

/// lens's `deal`: the next index of a deck of `n` cards without repeats;
/// when the deck changed size or ran out, a fresh Fisher-Yates shuffle (one
/// random number per position from the top down).
pub fn deal(state: Option<Deal>, n: usize, rand: &mut Rand) -> Option<(usize, Deal)> {
    let mut st = match state {
        Some(s) if s.n == n && !s.order.is_empty() => s,
        _ => {
            let mut order: Vec<usize> = (0..n).collect();
            for i in (1..n).rev() {
                #[allow(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    clippy::cast_precision_loss
                )]
                let j = (rand.take()? * (i + 1) as f64).floor() as usize;
                order.swap(i, j.min(i));
            }
            Deal { n, order }
        }
    };
    let i = st.order.pop()?;
    Some((i, st))
}

/// lens's deck odds: the weights (defaults overlaid by the person's), the
/// decks with a positive weight and cards (`fresh` needs none), and one
/// random number walked down the cumulative weights.
pub fn pick_deck(weights: &Json, sizes: &dyn Fn(&str) -> usize, rand: &mut Rand) -> Option<String> {
    let w = |d: &str| match weights.get(d) {
        Some(Json::Num(n)) => *n,
        Some(_) => f64::NAN,
        None => DEFAULT_WEIGHTS
            .iter()
            .find(|(k, _)| *k == d)
            .map_or(0.0, |(_, v)| *v),
    };
    let live: Vec<&str> = DECKS
        .iter()
        .copied()
        .filter(|d| w(d) > 0.0 && (*d == "fresh" || sizes(d) > 0))
        .collect();
    let mut r = rand.take()? * live.iter().fold(0.0, |a, d| a + w(d));
    let pick = live
        .iter()
        .find(|d| {
            r -= w(d);
            r < 0.0
        })
        .or(live.first())?;
    Some((*pick).to_owned())
}

/// Where a flashcard stands against the doc it was checked on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardState {
    /// The doc is unchanged at the remote trunk.
    Ok,
    /// The doc changed: the card is withheld until re-checked.
    Changed,
    /// The doc is gone from the trunk: withheld.
    Gone,
    /// The repository is not cloned here, so it cannot be checked: shown.
    NotHere,
    /// The card names no doc: shown.
    Unchecked,
}

impl CardState {
    /// The word `fun check` prints.
    pub fn name(self) -> &'static str {
        match self {
            CardState::Ok => "ok",
            CardState::Changed => "changed",
            CardState::Gone => "gone",
            CardState::NotHere => "not here",
            CardState::Unchecked => "unchecked",
        }
    }

    /// Shown, not withheld.
    pub fn shown(self) -> bool {
        matches!(
            self,
            CardState::Ok | CardState::NotHere | CardState::Unchecked
        )
    }
}

/// The repository (relative to the source root) and path a flashcard was
/// checked against, when it names its doc (`repo`, `source` and `blob`).
pub fn card_doc(card: &Json) -> Option<(String, String)> {
    let named = ["repo", "source", "blob"]
        .iter()
        .all(|k| js::truthy(card.get(k)));
    named.then(|| (js::string(card.get("repo")), js::string(card.get("source"))))
}

/// A flashcard's state. `cloned`: its repository is cloned here;
/// `trunk_blob`: the blob id `git rev-parse origin/main:<source>` printed,
/// trimmed, or `None` when it failed.
pub fn card_state(card: &Json, cloned: bool, trunk_blob: Option<&str>) -> CardState {
    if card_doc(card).is_none() {
        return CardState::Unchecked;
    }
    if !cloned {
        return CardState::NotHere;
    }
    match trunk_blob {
        None => CardState::Gone,
        Some(b) if card.get("blob").and_then(Json::as_str) == Some(b) => CardState::Ok,
        Some(_) => CardState::Changed,
    }
}

/// lens's `wrap`: words joined into lines of at most `w` UTF-16 units (a
/// longer word stands alone).
pub fn wrap(s: &str, w: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut line = String::new();
    for word in js::split_space(s).into_iter().filter(|x| !x.is_empty()) {
        if !line.is_empty() && js::len16(&line) + 1 + js::len16(word) > w {
            out.push(std::mem::take(&mut line));
            line.push_str(word);
        } else {
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
    }
    if !line.is_empty() {
        out.push(line);
    }
    out
}

/// lens's `chop`: a path cut into lines of `w` UTF-16 units (it has no spaces
/// to wrap at; line terminators are dropped, as `.` skips them).
pub fn chop(s: &str, w: usize) -> Vec<String> {
    if js::len16(s) <= w {
        return vec![s.to_owned()];
    }
    let mut out = Vec::new();
    for run in s.split(js::is_line_terminator).filter(|r| !r.is_empty()) {
        let mut rest = run;
        while !rest.is_empty() {
            let at = js::byte_at16(rest, w).max(rest.chars().next().map_or(0, char::len_utf8));
            out.push(rest[..at].to_owned());
            rest = &rest[at..];
        }
    }
    if out.is_empty() {
        vec![s.to_owned()]
    } else {
        out
    }
}

/// lens's `artOf`: a card's picture as lines (array or newline-separated
/// string), tabs as two spaces, each cut to 60 units.
pub fn art_of(a: Option<&Json>) -> String {
    let lines: Vec<String> = match a {
        Some(Json::Arr(xs)) => xs.iter().map(|l| js::string(Some(l))).collect(),
        Some(Json::Str(s)) => s.split('\n').map(str::to_owned).collect(),
        _ => vec![],
    };
    lines
        .iter()
        .map(|l| js::slice(&l.replace('\t', "  "), 0, Some(60)).to_owned())
        .collect::<Vec<_>>()
        .join("\n")
}

fn tpl(v: Option<&Json>) -> String {
    js::string(v)
}

/// The face of a `mind` card: the quotation (and its English), who said it
/// where, and a caption naming the tier when it is not `classic`.
pub fn mind_card(m: &Json) -> Json {
    let is_title = m.get("verdict").and_then(Json::as_str) == Some("title");
    let mut text = wrap(&format!("“{}”", tpl(m.get("quote"))), ARTW);
    if js::truthy(m.get("english")) {
        text.extend(wrap(&format!("({})", tpl(m.get("english"))), ARTW));
    }
    let foot = if is_title {
        format!(
            "— title of {}'s {}",
            tpl(m.get("who")),
            tpl(m.get("source"))
        )
    } else {
        format!("— {}, {}", tpl(m.get("who")), tpl(m.get("source")))
    };
    let tier = match m.get("tier") {
        Some(t) if t.truthy() && t.as_str() != Some("classic") => format!("{} · ", tpl(Some(t))),
        _ => String::new(),
    };
    let topic = match m.get("concept") {
        None | Some(Json::Null) => js::string_or(m.get("field"), ""),
        c => js::string(c),
    };
    js_obj! {
        "kind" => "art",
        "deck" => "mind",
        "art" => art_of(m.get("art")),
        "text" => text,
        "foot" => wrap(&foot, ARTW),
        "caption" => format!(
            "✦ for fun · {tier}{}{topic}{OFF_HINT}",
            if is_title { "a title, not a quote · " } else { "" }
        ),
    }
}

fn rarity_mark(r: &str) -> &'static str {
    match r {
        "common" => "●",
        "uncommon" => "◆",
        "rare" => "★",
        "mythic" => "✶",
        _ => "",
    }
}

/// The face of a `custom` card: name and rarity, type, up to four stats on a
/// 0-10 bar, ability text and flavour.
pub fn custom_card(g: &Json) -> Json {
    let stats: Vec<Json> = match g.get("stats") {
        Some(Json::Obj(es)) => es
            .iter()
            .take(4)
            .map(|(k, v)| {
                let n = match js::number(Some(v)) {
                    x if x == 0.0 || x.is_nan() => 0.0,
                    x => x,
                };
                Json::Arr(vec![Json::from(k.as_str()), Json::Num(n.clamp(0.0, 10.0))])
            })
            .collect(),
        Some(Json::Arr(xs)) => xs
            .iter()
            .take(4)
            .enumerate()
            .map(|(i, v)| {
                let n = match js::number(Some(v)) {
                    x if x == 0.0 || x.is_nan() => 0.0,
                    x => x,
                };
                Json::Arr(vec![
                    Json::from(i.to_string()),
                    Json::Num(n.clamp(0.0, 10.0)),
                ])
            })
            .collect(),
        _ => vec![],
    };
    let title = match g.get("rarity") {
        Some(r) if r.truthy() => {
            let rs = tpl(Some(r));
            format!("{}  {} {rs}", tpl(g.get("name")), rarity_mark(&rs))
        }
        _ => tpl(g.get("name")),
    };
    let sub = match g.get("type") {
        None | Some(Json::Null) => Json::from("Card"),
        Some(t) => t.clone(),
    };
    let body = match g.get("ability") {
        None | Some(Json::Null) => js::string_or(g.get("caper"), ""),
        a => js::string(a),
    };
    let foot = if js::truthy(g.get("flavor")) {
        wrap(&js::string(g.get("flavor")), ARTW)
    } else {
        vec![]
    };
    js_obj! {
        "kind" => "art",
        "deck" => "custom",
        "art" => art_of(g.get("art")),
        "title" => title,
        "sub" => sub,
        "stats" => Json::Arr(stats),
        "text" => wrap(&body, ARTW),
        "foot" => foot,
        "caption" => format!("✦ for fun · custom card{OFF_HINT}"),
    }
}

fn status_word(s: Option<&Json>) -> &'static str {
    match s.and_then(Json::as_str) {
        Some("built") => "built",
        Some("partly built") => "partly built",
        Some("designed") => "designed, not built",
        _ => "real concept",
    }
}

/// The face of a flashcard: title, idea lines, the doc it rests on, and its
/// status in the caption.
pub fn flash_card(c: &Json) -> Json {
    let idea: Vec<String> = match c.get("idea") {
        Some(Json::Arr(xs)) => xs.iter().map(|l| js::string(Some(l))).collect(),
        v => vec![js::string_or(v, "")],
    };
    let foot = if js::truthy(c.get("source")) {
        let src = if js::truthy(c.get("repo")) {
            let repo = js::string(c.get("repo"));
            format!(
                "{}: {}",
                repo.rsplit('/').next().unwrap_or(""),
                tpl(c.get("source"))
            )
        } else {
            js::string(c.get("source"))
        };
        chop(&src, ARTW)
    } else {
        vec![]
    };
    let checked = if js::truthy(c.get("checked")) {
        format!(" · checked {}", tpl(c.get("checked")))
    } else {
        String::new()
    };
    js_obj! {
        "kind" => "art",
        "deck" => "card",
        "art" => art_of(c.get("art")),
        "title" => format!("◇ {}", tpl(c.get("title"))),
        "text" => idea.iter().flat_map(|l| wrap(l, ARTW)).collect::<Vec<_>>(),
        "foot" => foot,
        "caption" => format!("◇ flashcard · {}{checked}{OFF_HINT}", status_word(c.get("status"))),
    }
}

/// A card's face for its deck (`mind`, `custom` or `card`).
pub fn face(deck: &str, item: &Json) -> Option<Json> {
    match deck {
        "mind" => Some(mind_card(item)),
        "custom" => Some(custom_card(item)),
        "card" => Some(flash_card(item)),
        _ => None,
    }
}

/// A `fresh` card from the model's reply, and the recent-concepts list with
/// its concept appended (the last 50 are kept); `None` when the reply holds
/// no `line` or no `art` array.
pub fn fresh_card(reply: &str, recent: &[String]) -> Option<(Json, Vec<String>)> {
    let o = js::parse_braced(reply)?;
    if !js::truthy(o.get("line")) {
        return None;
    }
    let art = o.get("art").and_then(Json::as_array)?;
    let mut rec: Vec<String> = recent.to_vec();
    rec.push(js::string(o.get("concept")));
    let rec = rec.split_off(rec.len().saturating_sub(50));
    let foot = if js::truthy(o.get("who")) {
        vec![format!("after {}", tpl(o.get("who")))]
    } else {
        vec![]
    };
    let card = js_obj! {
        "kind" => "art",
        "deck" => "fresh",
        "art" => art_of(Some(&Json::Arr(art.iter().take(7).cloned().collect()))),
        "text" => wrap(&js::string(o.get("line")), ARTW),
        "foot" => foot,
        "caption" => format!(
            "✦ for fun · made fresh, not a quote · {}{OFF_HINT}",
            js::string_or(o.get("concept"), "")
        ),
    };
    Some((card, rec))
}

/// One draw from a pack deck as lens's `drawFrom` does it: up to 12 deals
/// (fewer for a small deck), skipping flashcards that are withheld. Returns
/// the index drawn, if any, and the deck's deal after.
pub fn draw_index(
    deck: &str,
    n: usize,
    mut state: Option<Deal>,
    shown: &dyn Fn(usize) -> bool,
    rand: &mut Rand,
) -> Option<(Option<usize>, Option<Deal>)> {
    for _ in 0..n.min(12) {
        let (i, st) = deal(state, n, rand)?;
        state = Some(st);
        if deck == "card" && !shown(i) {
            continue;
        }
        return Some((Some(i), state));
    }
    Some((None, state))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_two_base36_characters() {
        assert_eq!(code_of(""), "00");
        assert_eq!(code_of("a"), "2p"); // 97 = 2*36 + 25
        let ids: Vec<String> = ["x1", "x2", "x3"].iter().map(|s| (*s).into()).collect();
        assert_eq!(by_code(&ids, &code_of("x2")), Some(1));
        assert_eq!(by_code(&ids, "1"), Some(2));
        assert_eq!(by_code(&ids, "0"), None);
    }

    #[test]
    fn deal_shows_every_card_once_before_a_repeat() {
        let xs = [0.5, 0.1, 0.9, 0.3, 0.7];
        let mut seen = vec![];
        let mut st = None;
        let mut r = Rand::new(&xs);
        for _ in 0..4 {
            let (i, s) = deal(st, 4, &mut r).unwrap();
            seen.push(i);
            st = Some(s);
        }
        seen.sort_unstable();
        assert_eq!(seen, vec![0, 1, 2, 3]);
        assert_eq!(r.used, 3);
    }

    #[test]
    fn withholding_states() {
        let c: Json =
            serde_json::from_str(r#"{"repo":"o/r","source":"a.md","blob":"b1"}"#).unwrap();
        assert_eq!(card_state(&c, true, Some("b1")), CardState::Ok);
        assert_eq!(card_state(&c, true, Some("b2")), CardState::Changed);
        assert_eq!(card_state(&c, true, None), CardState::Gone);
        assert_eq!(card_state(&c, false, None), CardState::NotHere);
        assert_eq!(
            card_state(&Json::object(vec![]), true, None),
            CardState::Unchecked
        );
        assert!(!CardState::Changed.shown() && CardState::NotHere.shown());
    }

    #[test]
    fn wrap_and_chop() {
        assert_eq!(wrap("aa bb cc", 5), vec!["aa bb", "cc"]);
        assert_eq!(chop("abcdefg", 3), vec!["abc", "def", "g"]);
    }
}
