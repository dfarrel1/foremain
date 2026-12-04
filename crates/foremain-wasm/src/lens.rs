//! Operations 1-99: lens and `foremain fun` (design 7.1, phase 7).
//!
//! Each operation takes one JSON object and returns one JSON value: an
//! object, or `null` where today's TypeScript function returns nothing.
//! Requests are read with JavaScript's key order ([`Json`]), so a field whose
//! order shows (a custom card's stats) comes out as lens shows it.

use std::collections::BTreeMap;

use foremain_core::cards::{self, Deal, Rand};
use foremain_core::edit_diff::{edit_diff, real_lines};
use foremain_core::fun::{self, PyRandom};
use foremain_core::js::{self, Json};
use foremain_core::js_obj;
use foremain_core::{narrate, transcript};

/// `{text}` → `{value}`: lens's `parseJson` (first `{` to last `}`).
pub const OP_PARSE_JSON: u32 = 1;
/// `{text}` → `{digest, text}`: the overview reply's four lists, and Markdown.
pub const OP_DIGEST: u32 = 2;
/// `{main, subagents}` → token tally: where a transcript's tokens went.
pub const OP_TOKENS: u32 = 3;
/// `{file_text, old_string, new_string}` → `{diff, added, removed}` or null.
pub const OP_EDIT_DIFF: u32 = 4;
/// `{snippet, files}` → the snippet with the file's real lines.
pub const OP_REAL_LINES: u32 = 5;
/// `{id}` → `{code}`: a card's two-character code.
pub const OP_CARD_CODE: u32 = 6;
/// `{ids, code}` → `{index}`: which card a code (or `1`-`9`) names.
pub const OP_BY_CODE: u32 = 7;
/// `{state, n, random}` → `{index, state, used}`: lens's deal.
pub const OP_DEAL: u32 = 8;
/// `{deck, items, state, docs, random}` → `{card, state, used}`: one draw
/// from a pack deck, withheld flashcards skipped.
pub const OP_DRAW: u32 = 10;
/// `{packs, weights, deals, only, docs, random}` → `{deck, card, deals, used}`:
/// one break card; for `fresh` the card is null and the caller asks the model.
pub const OP_BREAK_CARD: u32 = 11;
/// `{deck, item}` → the card face.
pub const OP_FACE: u32 = 12;
/// `{reply, recent}` → `{card, recent}` or null: a model-made `fresh` card.
pub const OP_FRESH: u32 = 13;
/// `{card, cloned, trunk_blob}` → `{state, shown}`: flashcard withholding.
pub const OP_CARD_STATE: u32 = 14;
/// `{headline, reply}` → `{said}`.
pub const OP_ALREADY_SAID: u32 = 15;
/// `{reply, said, last_said, files}` → `{beat, suppressed, decision, ask}` or null.
pub const OP_NARRATION: u32 = 16;
/// `{prev, reply, now}` → the work map or null.
pub const OP_MAP_UPDATE: u32 = 17;
/// `{label, items, now}` → `{line}`.
pub const OP_LANE_LINE: u32 = 18;
/// `{tool, input}` → `{kind}`: the kind of work a tool call is.
pub const OP_WORK_KIND: u32 = 19;
/// `{tool, event}` → `{label}`.
pub const OP_LABEL: u32 = 20;
/// `{tool, event}` → `{input}`: the call's text the narrator sees.
pub const OP_INPUT: u32 = 21;
/// `{ms}` → `{text}`.
pub const OP_DUR: u32 = 22;
/// `{n}` → `{text}`.
pub const OP_TOK: u32 = 23;
/// `{text, width}` → `{text}`: cut to terminal columns.
pub const OP_CUT: u32 = 24;
/// `{text, n}` → `{text}`: lens's `clip`.
pub const OP_CLIP: u32 = 25;
/// `{seed, sizes, weights, only, deals, withheld, draws}` → `{draws, deals}`:
/// `foremain fun` draws from a seeded CPython-compatible generator.
pub const OP_FUN_DRAW: u32 = 30;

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

fn strings(v: Option<&Json>) -> Vec<String> {
    v.and_then(Json::as_array)
        .unwrap_or(&[])
        .iter()
        .map(|x| js::string(Some(x)))
        .collect()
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

fn files(r: &Json) -> impl Fn(&str) -> Option<String> + '_ {
    move |p: &str| {
        r.get("files")
            .and_then(|f| f.get(p))
            .and_then(Json::as_str)
            .map(str::to_owned)
    }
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

fn op_draw(r: &Json) -> Out {
    let deck = text(r, "deck")?;
    let items = field(r, "items")?
        .as_array()
        .ok_or("\"items\" is not an array")?;
    let xs = randoms(r)?;
    let mut rand = Rand::new(&xs);
    let (i, st) = draw(
        deck,
        items,
        Deal::from_json(r.get("state")),
        r.get("docs"),
        &mut rand,
    )?;
    let card = i.and_then(|i| cards::face(deck, &items[i]));
    Ok(js_obj! {
        "card" => card,
        "state" => st.map(|s| s.json()),
        "used" => n(rand.used),
    })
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

fn op_fun_draw(r: &Json) -> Out {
    let seed = num(r, "seed")?;
    if !(seed >= 0.0 && seed.fract() == 0.0 && seed < 2f64.powi(53)) {
        return Err("\"seed\" is not a whole number below 2^53".into());
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let mut rng = PyRandom::new(seed as u64);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let sizes: BTreeMap<String, usize> = match field(r, "sizes")? {
        Json::Obj(es) => es
            .iter()
            .map(|(k, v)| (k.clone(), js::number(Some(v)).max(0.0) as usize))
            .collect(),
        _ => return Err("\"sizes\" is not an object".into()),
    };
    let mut weights: BTreeMap<String, f64> = fun::fun_decks()
        .map(|d| (d.to_owned(), fun::default_weight(d)))
        .collect();
    if let Some(Json::Obj(es)) = r.get("weights") {
        for (k, v) in es {
            weights.insert(k.clone(), js::number(Some(v)));
        }
    }
    let mut deals: BTreeMap<String, Deal> = match r.get("deals") {
        Some(Json::Obj(es)) => es
            .iter()
            .filter_map(|(k, v)| Deal::from_json(Some(v)).map(|d| (k.clone(), d)))
            .collect(),
        _ => BTreeMap::new(),
    };
    let withheld = strings(r.get("withheld"));
    let only = r.get("only").and_then(Json::as_str);
    let mut out = Vec::new();
    for _ in 0..count(r, "draws")? {
        let d = fun::draw(
            &sizes,
            &weights,
            only,
            &mut deals,
            &|deck, i| !withheld.contains(&format!("{deck}:{i}")),
            &mut rng,
        );
        out.push(match d {
            Some((deck, i)) => js_obj! { "deck" => deck, "index" => n(i) },
            None => Json::Null,
        });
    }
    Ok(js_obj! {
        "draws" => Json::Arr(out),
        "deals" => Json::object(deals.into_iter().map(|(k, v)| (k, v.json())).collect()),
    })
}

/// Run lens operation `op` (1-99) on its request.
pub fn call(op: u32, r: &Json) -> Out {
    match op {
        OP_PARSE_JSON => Ok(js_obj! { "value" => narrate::parse_json(text(r, "text")?) }),
        OP_DIGEST => {
            let d = narrate::parse_digest(text(r, "text")?);
            let md = d.as_ref().map_or_else(String::new, narrate::digest_text);
            Ok(js_obj! { "digest" => d, "text" => md })
        }
        OP_TOKENS => Ok(transcript::tally(
            text(r, "main")?,
            &strings(r.get("subagents")),
        )),
        OP_EDIT_DIFF => {
            let (Some(old), Some(new)) = (
                r.get("old_string").and_then(Json::as_str),
                r.get("new_string").and_then(Json::as_str),
            ) else {
                return Ok(Json::Null);
            };
            let d = edit_diff(r.get("file_text").and_then(Json::as_str), old, new);
            Ok(js_obj! { "diff" => d.diff, "added" => n(d.added), "removed" => n(d.removed) })
        }
        OP_REAL_LINES => Ok(real_lines(field(r, "snippet")?, &files(r))),
        OP_CARD_CODE => Ok(js_obj! { "code" => cards::code_of(text(r, "id")?) }),
        OP_BY_CODE => {
            let ids = strings(r.get("ids"));
            Ok(js_obj! { "index" => cards::by_code(&ids, text(r, "code")?).map(n) })
        }
        OP_DEAL => {
            let xs = randoms(r)?;
            let mut rand = Rand::new(&xs);
            let (i, st) = cards::deal(Deal::from_json(r.get("state")), count(r, "n")?, &mut rand)
                .ok_or(RAN_OUT)?;
            Ok(js_obj! { "index" => n(i), "state" => st.json(), "used" => n(rand.used) })
        }
        OP_DRAW => op_draw(r),
        OP_BREAK_CARD => op_break_card(r),
        OP_FACE => Ok(cards::face(text(r, "deck")?, field(r, "item")?).unwrap_or(Json::Null)),
        OP_FRESH => Ok(
            match cards::fresh_card(text(r, "reply")?, &strings(r.get("recent"))) {
                Some((card, recent)) => js_obj! { "card" => card, "recent" => recent },
                None => Json::Null,
            },
        ),
        OP_CARD_STATE => {
            let s = cards::card_state(
                field(r, "card")?,
                js::truthy(r.get("cloned")),
                r.get("trunk_blob").and_then(Json::as_str),
            );
            Ok(js_obj! { "state" => s.name(), "shown" => s.shown() })
        }
        OP_ALREADY_SAID => Ok(js_obj! {
            "said" => narrate::already_said(text(r, "headline")?, text(r, "reply")?),
        }),
        OP_NARRATION => {
            let said = strings(r.get("said"));
            let last = r.get("last_said").and_then(Json::as_str).unwrap_or("");
            Ok(
                match narrate::narration(text(r, "reply")?, &said, last, &files(r)) {
                    Some(x) => js_obj! {
                        "beat" => x.beat,
                        "suppressed" => x.suppressed,
                        "decision" => x.decision,
                        "ask" => x.ask,
                    },
                    None => Json::Null,
                },
            )
        }
        OP_MAP_UPDATE => Ok(
            narrate::map_update(r.get("prev"), text(r, "reply")?, num(r, "now")?)
                .unwrap_or(Json::Null),
        ),
        OP_LANE_LINE => {
            let items = r.get("items").and_then(Json::as_array).unwrap_or(&[]);
            Ok(js_obj! {
                "line" => narrate::lane_line(text(r, "label")?, items, num(r, "now")?),
            })
        }
        OP_WORK_KIND => Ok(js_obj! {
            "kind" => narrate::work_kind(text(r, "tool")?, text(r, "input")?),
        }),
        OP_LABEL => Ok(js_obj! {
            "label" => narrate::label_for(text(r, "tool")?, field(r, "event")?),
        }),
        OP_INPUT => Ok(js_obj! {
            "input" => narrate::input_for(text(r, "tool")?, field(r, "event")?),
        }),
        OP_DUR => Ok(js_obj! { "text" => narrate::dur(num(r, "ms")?) }),
        OP_TOK => Ok(js_obj! { "text" => narrate::tok(num(r, "n")?) }),
        OP_CUT => Ok(js_obj! { "text" => narrate::cut(text(r, "text")?, count(r, "width")?) }),
        OP_CLIP => Ok(js_obj! { "text" => js::clip(text(r, "text")?, count(r, "n")?) }),
        OP_FUN_DRAW => op_fun_draw(r),
        _ => Err(foremain_core::NOT_BUILT.into()),
    }
}
