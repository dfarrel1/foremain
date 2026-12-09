//! Operations 1-99: lens (design 7.1, phase 7).
//!
//! Each operation takes one JSON object and returns one JSON value. lens
//! (`adapters/claude-code/lens/hooks/register.tsx`) calls these five: the
//! break card, a tool call's label, a duration, a cut to terminal columns and
//! `clip`. Requests are read with JavaScript's key order ([`Json`]), so a
//! field whose order shows (a custom card's stats) comes out as lens shows it.

use foremain_core::cards::{self, Deal, Rand};
use foremain_core::js::{self, Json};
use foremain_core::js_obj;
use foremain_core::narrate;

/// `{packs, weights, deals, only, docs, random}` → `{deck, card, deals, used}`:
/// one break card; for `fresh` the card is null and the caller asks the model.
pub const OP_BREAK_CARD: u32 = 11;
/// `{tool, event}` → `{label}`.
pub const OP_LABEL: u32 = 20;
/// `{ms}` → `{text}`.
pub const OP_DUR: u32 = 22;
/// `{text, width}` → `{text}`: cut to terminal columns.
pub const OP_CUT: u32 = 24;
/// `{text, n}` → `{text}`: lens's `clip`.
pub const OP_CLIP: u32 = 25;

type Out = Result<Json, String>;

fn field<'a>(r: &'a Json, k: &str) -> Result<&'a Json, String> {
    r.get(k).ok_or_else(|| format!("request has no \"{k}\""))
}

fn text<'a>(r: &'a Json, k: &str) -> Result<&'a str, String> {
    field(r, k)?
        .as_str()
        .ok_or_else(|| format!("\"{k}\" is not a string"))
}

fn num(r: &Json, k: &str) -> Result<f64, String> {
    match field(r, k)? {
        Json::Num(n) => Ok(*n),
        _ => Err(format!("\"{k}\" is not a number")),
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn count(r: &Json, k: &str) -> Result<usize, String> {
    let n = num(r, k)?;
    if n >= 0.0 && n.fract() == 0.0 {
        Ok(n as usize)
    } else {
        Err(format!("\"{k}\" is not a count"))
    }
}

fn randoms(r: &Json) -> Result<Vec<f64>, String> {
    field(r, "random")?
        .as_array()
        .ok_or("\"random\" is not an array")?
        .iter()
        .map(|x| match x {
            Json::Num(n) if (0.0..1.0).contains(n) => Ok(*n),
            _ => Err("\"random\" holds a value outside [0, 1)".to_owned()),
        })
        .collect()
}

const RAN_OUT: &str = "\"random\" ran out: supply more numbers";

#[allow(clippy::cast_precision_loss)]
fn n(x: usize) -> Json {
    Json::Num(x as f64)
}

/// Withholding facts for flashcards: `docs.cloned` lists repositories cloned
/// here, `docs.trunk["<repo>:<source>"]` the blob at the remote trunk.
fn shown(docs: Option<&Json>, card: &Json) -> bool {
    let Some((repo, source)) = cards::card_doc(card) else {
        return true;
    };
    let cloned = docs
        .and_then(|d| d.get("cloned"))
        .and_then(Json::as_array)
        .is_some_and(|a| a.iter().any(|x| x.as_str() == Some(&repo)));
    let key = format!("{repo}:{source}");
    let blob = docs
        .and_then(|d| d.get("trunk"))
        .and_then(|t| t.get(&key))
        .and_then(Json::as_str);
    cards::card_state(card, cloned, blob).shown()
}

fn draw(
    deck: &str,
    items: &[Json],
    state: Option<Deal>,
    docs: Option<&Json>,
    rand: &mut Rand,
) -> Result<(Option<usize>, Option<Deal>), String> {
    if items.is_empty() {
        return Ok((None, state));
    }
    cards::draw_index(deck, items.len(), state, &|i| shown(docs, &items[i]), rand)
        .ok_or_else(|| RAN_OUT.to_owned())
}

fn op_break_card(r: &Json) -> Out {
    let empty = Json::object(vec![]);
    let packs = r.get("packs").unwrap_or(&empty);
    let deck_items = |d: &str| packs.get(d).and_then(Json::as_array).unwrap_or(&[]);
    let xs = randoms(r)?;
    let mut rand = Rand::new(&xs);
    let deck = match r.get("only").and_then(Json::as_str) {
        Some(d) => d.to_owned(),
        None => match cards::pick_deck(
            r.get("weights").unwrap_or(&empty),
            &|d| deck_items(d).len(),
            &mut rand,
        ) {
            Some(d) => d,
            None if rand.used == 0 => return Err(RAN_OUT.into()),
            // No deck has a positive weight and cards.
            None => {
                return Ok(js_obj! {
                    "deck" => Json::Null,
                    "card" => Json::Null,
                    "deals" => r.get("deals").cloned(),
                    "used" => n(rand.used),
                });
            }
        },
    };
    let mut deals = match r.get("deals") {
        Some(Json::Obj(es)) => es.clone(),
        _ => vec![],
    };
    let mut card = Json::Null;
    if deck != "fresh" {
        let items = deck_items(&deck);
        let st = Deal::from_json(deals.iter().find(|(k, _)| *k == deck).map(|(_, v)| v));
        let (i, st) = draw(&deck, items, st, r.get("docs"), &mut rand)?;
        if let Some(st) = st {
            deals.retain(|(k, _)| *k != deck);
            deals.push((deck.clone(), st.json()));
        }
        card = i
            .and_then(|i| cards::face(&deck, &items[i]))
            .unwrap_or(Json::Null);
    }
    Ok(js_obj! {
        "deck" => deck,
        "card" => card,
        "deals" => Json::object(deals),
        "used" => n(rand.used),
    })
}

/// Run lens operation `op` (1-99) on its request.
pub fn call(op: u32, r: &Json) -> Out {
    match op {
        OP_BREAK_CARD => op_break_card(r),
        OP_LABEL => Ok(js_obj! {
            "label" => narrate::label_for(text(r, "tool")?, field(r, "event")?),
        }),
        OP_DUR => Ok(js_obj! { "text" => narrate::dur(num(r, "ms")?) }),
        OP_CUT => Ok(js_obj! { "text" => narrate::cut(text(r, "text")?, count(r, "width")?) }),
        OP_CLIP => Ok(js_obj! { "text" => js::clip(text(r, "text")?, count(r, "n")?) }),
        _ => Err(foremain_core::NOT_BUILT.into()),
    }
}
