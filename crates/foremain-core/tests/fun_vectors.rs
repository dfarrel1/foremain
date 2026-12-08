//! Parity with today's `fun` (design 17): the cases in `fixtures/fun.json`
//! were captured from today's Python `fun` by `cargo xtask vectors`, and
//! `foremain fun`'s core gives the same results, compared as canonical JSON.
//!
//! - op 30: seeded draws (`fun::draw` with Python's generator), deck odds,
//!   `only`, carried deals and withheld cards.
//! - op 14: flashcard withholding (`cards::card_state`).

use std::collections::BTreeMap;

use foremain_core::cards::{self, Deal};
use foremain_core::fun::{self, PyRandom};
use foremain_core::js::{self, Json};
use foremain_core::js_obj;

#[allow(clippy::cast_precision_loss)]
fn n(x: usize) -> Json {
    Json::Num(x as f64)
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn fun_draw(r: &Json) -> Json {
    let num = |k: &str| js::number(r.get(k));
    let mut rng = PyRandom::new(num("seed") as u64);
    let sizes: BTreeMap<String, usize> = match r.get("sizes") {
        Some(Json::Obj(es)) => es
            .iter()
            .map(|(k, v)| (k.clone(), js::number(Some(v)).max(0.0) as usize))
            .collect(),
        _ => panic!("\"sizes\" is not an object"),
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
    let withheld: Vec<String> = r
        .get("withheld")
        .and_then(Json::as_array)
        .unwrap_or(&[])
        .iter()
        .map(|x| js::string(Some(x)))
        .collect();
    let only = r.get("only").and_then(Json::as_str);
    let draws = (0..num("draws") as usize)
        .map(|_| {
            match fun::draw(
                &sizes,
                &weights,
                only,
                &mut deals,
                &|deck, i| !withheld.contains(&format!("{deck}:{i}")),
                &mut rng,
            ) {
                Some((deck, i)) => js_obj! { "deck" => deck, "index" => n(i) },
                None => Json::Null,
            }
        })
        .collect();
    js_obj! {
        "draws" => Json::Arr(draws),
        "deals" => Json::object(deals.into_iter().map(|(k, v)| (k, v.json())).collect()),
    }
}

fn card_state(r: &Json) -> Json {
    let s = cards::card_state(
        r.get("card").expect("card"),
        js::truthy(r.get("cloned")),
        r.get("trunk_blob").and_then(Json::as_str),
    );
    js_obj! { "state" => s.name(), "shown" => s.shown() }
}

#[test]
fn core_matches_todays_fun() {
    let path = format!("{}/tests/fixtures/fun.json", env!("CARGO_MANIFEST_DIR"));
    let doc = Json::parse(&std::fs::read_to_string(&path).expect(&path)).expect("fun.json is JSON");
    let cases = doc.get("cases").and_then(Json::as_array).expect("cases");
    assert_eq!(
        cases.len(),
        16,
        "fun.json has 8 draw and 8 withholding cases"
    );
    let mut failed = Vec::new();
    for c in cases {
        let name = c.get("name").and_then(Json::as_str).unwrap_or("?");
        let req = c.get("request").expect("request");
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let op = js::number(c.get("op")) as u32;
        let got = match op {
            30 => fun_draw(req),
            14 => card_state(req),
            op => panic!("{name}: op {op} is not a fun case"),
        };
        let (got, want) = (
            got.canonical(),
            c.get("response").expect("response").canonical(),
        );
        if got != want {
            failed.push(format!("{name}:\n  want {want}\n  got  {got}"));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
