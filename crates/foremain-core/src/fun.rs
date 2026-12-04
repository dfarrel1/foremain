//! `foremain fun` draws (design 8.1; phase 7), ported from today's `fun`.
//!
//! Today's `fun` draws with Python's `random` module: deck odds with
//! `random.choices`, each deck dealt without repeats from a
//! `random.shuffle`d order kept in `deal.json`. [`PyRandom`] reproduces
//! `CPython`'s Mersenne Twister, its integer seeding, `random()`,
//! `getrandbits`, `_randbelow`, `shuffle` and weighted `choices`, so a draw
//! from a fixed seed matches today's tool card for card. The seed itself
//! comes from the caller.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::Deserialize;

use crate::cards::{DECKS, Deal};
use crate::js::Json;

const N: usize = 624;
const M: usize = 397;

/// `CPython`'s `random.Random`: `MT19937` with `CPython`'s seeding and draws.
#[derive(Debug, Clone)]
pub struct PyRandom {
    mt: Box<[u32; N]>,
    index: usize,
}

impl PyRandom {
    /// `random.seed(seed)` for an integer seed (its absolute value, as
    /// 32-bit words, least significant first).
    pub fn new(seed: u64) -> PyRandom {
        #[allow(clippy::cast_possible_truncation)]
        let key: Vec<u32> = if seed >> 32 == 0 {
            vec![seed as u32]
        } else {
            vec![seed as u32, (seed >> 32) as u32]
        };
        let mut r = PyRandom {
            mt: Box::new([0; N]),
            index: N,
        };
        r.init_genrand(19_650_218);
        let mut i = 1;
        let mut j = 0;
        for _ in 0..N.max(key.len()) {
            let prev = r.mt[i - 1] ^ (r.mt[i - 1] >> 30);
            #[allow(clippy::cast_possible_truncation)]
            let jj = j as u32;
            r.mt[i] = (r.mt[i] ^ prev.wrapping_mul(1_664_525))
                .wrapping_add(key[j])
                .wrapping_add(jj);
            i += 1;
            j += 1;
            if i >= N {
                r.mt[0] = r.mt[N - 1];
                i = 1;
            }
            if j >= key.len() {
                j = 0;
            }
        }
        for _ in 0..N - 1 {
            let prev = r.mt[i - 1] ^ (r.mt[i - 1] >> 30);
            #[allow(clippy::cast_possible_truncation)]
            let ii = i as u32;
            r.mt[i] = (r.mt[i] ^ prev.wrapping_mul(1_566_083_941)).wrapping_sub(ii);
            i += 1;
            if i >= N {
                r.mt[0] = r.mt[N - 1];
                i = 1;
            }
        }
        r.mt[0] = 0x8000_0000;
        r
    }

    fn init_genrand(&mut self, s: u32) {
        self.mt[0] = s;
        for i in 1..N {
            #[allow(clippy::cast_possible_truncation)]
            let ii = i as u32;
            self.mt[i] = 1_812_433_253u32
                .wrapping_mul(self.mt[i - 1] ^ (self.mt[i - 1] >> 30))
                .wrapping_add(ii);
        }
        self.index = N;
    }

    fn genrand(&mut self) -> u32 {
        const MAG: [u32; 2] = [0, 0x9908_b0df];
        if self.index >= N {
            for k in 0..N {
                let y = (self.mt[k] & 0x8000_0000) | (self.mt[(k + 1) % N] & 0x7fff_ffff);
                self.mt[k] = self.mt[(k + M) % N] ^ (y >> 1) ^ MAG[(y & 1) as usize];
            }
            self.index = 0;
        }
        let mut y = self.mt[self.index];
        self.index += 1;
        y ^= y >> 11;
        y ^= (y << 7) & 0x9d2c_5680;
        y ^= (y << 15) & 0xefc6_0000;
        y ^ (y >> 18)
    }

    /// `random()`: a double in `[0, 1)` from 53 random bits.
    pub fn random(&mut self) -> f64 {
        let a = f64::from(self.genrand() >> 5);
        let b = f64::from(self.genrand() >> 6);
        (a * 67_108_864.0 + b) * (1.0 / 9_007_199_254_740_992.0)
    }

    /// `getrandbits(k)` for `k <= 32`.
    pub fn getrandbits(&mut self, k: u32) -> u32 {
        if k == 0 {
            0
        } else {
            self.genrand() >> (32 - k)
        }
    }

    /// `_randbelow(n)`: uniform in `[0, n)` by rejection, `n > 0`.
    pub fn randbelow(&mut self, n: u32) -> u32 {
        let k = 32 - n.leading_zeros();
        let mut r = self.getrandbits(k);
        while r >= n {
            r = self.getrandbits(k);
        }
        r
    }

    /// `shuffle(x)`.
    pub fn shuffle<T>(&mut self, x: &mut [T]) {
        for i in (1..x.len()).rev() {
            #[allow(clippy::cast_possible_truncation)]
            let j = self.randbelow((i + 1) as u32) as usize;
            x.swap(i, j);
        }
    }

    /// `choices(population, weights)[0]`: the index chosen.
    pub fn choice_weighted(&mut self, weights: &[f64]) -> Option<usize> {
        let mut cum = Vec::with_capacity(weights.len());
        let mut acc = 0.0;
        for w in weights {
            acc += w;
            cum.push(acc);
        }
        let total = *cum.last()?;
        if total <= 0.0 || !total.is_finite() {
            return None;
        }
        let x = self.random() * total;
        // bisect_right(cum, x, 0, len - 1)
        let hi = cum.len() - 1;
        Some(cum[..hi].partition_point(|c| *c <= x))
    }
}

/// Schema version of a card pack file.
pub const PACK_SCHEMA_VERSION: u32 = 1;

/// A card pack: `packs/*.json` in the release, and a person's own packs in
/// `~/.config/fun/packs/` (design 12). `kind` names the deck its items join:
/// `mind`, `custom` or `card`; a pack of any other kind is not read.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct Pack {
    /// On-disk schema version (`1`); packs written before it was stamped
    /// carry none.
    #[serde(default)]
    pub schema_version: Option<u32>,
    /// The deck the items join.
    pub kind: String,
    /// The cards. A `mind` card has `who`, `source`, `quote` and optionally
    /// `english`, `concept`, `field`, `tier`, `verdict`, `art`; a `custom`
    /// card `name`, `rarity`, `type`, `stats`, `ability`, `flavor`, `art`;
    /// a flashcard `title`, `idea`, `art`, and for withholding `repo`,
    /// `source`, `blob`, `status`, `checked`.
    #[schemars(with = "Vec<serde_json::Value>")]
    pub items: Vec<Json>,
}

impl Pack {
    /// The deck this pack's cards join, when `foremain fun` reads its kind.
    pub fn deck(&self) -> Option<&'static str> {
        fun_decks().find(|d| *d == self.kind)
    }
}

/// `mind` card tiers, mildest first. The first three are clean; `mild`,
/// `spicy` and `scorching` are profane.
pub const TIERS: [&str; 6] = [
    "classic",
    "deep-cut",
    "unusual",
    "mild",
    "spicy",
    "scorching",
];

/// The tier limit when `fun.max_tier` is not set (design 12, defaults).
pub const DEFAULT_MAX_TIER: &str = "unusual";

/// A tier's place in [`TIERS`].
pub fn tier_rank(tier: &str) -> Option<usize> {
    TIERS.iter().position(|t| *t == tier)
}

/// Whether a card is within the tier limit `max` (a rank in [`TIERS`]). A
/// card with no tier is `classic`; a card with a tier not in [`TIERS`] is
/// over every limit.
pub fn within_tier(card: &Json, max: usize) -> bool {
    match card.get("tier") {
        None | Some(Json::Null) => true,
        Some(Json::Str(t)) => tier_rank(t).is_some_and(|r| r <= max),
        Some(_) => false,
    }
}

/// The decks `foremain fun` draws from, in order: lens's decks without
/// `fresh`, which only lens can make.
pub fn fun_decks() -> impl Iterator<Item = &'static str> {
    DECKS.into_iter().filter(|d| *d != "fresh")
}

/// Default odds for `foremain fun`: mind 4, custom 1, card 1.
pub fn default_weight(deck: &str) -> f64 {
    match deck {
        "mind" => 4.0,
        "custom" | "card" => 1.0,
        _ => 0.0,
    }
}

/// today's `fun` deal: the next index of a deck of `n`, reshuffled with
/// Python's `shuffle` when the deck changed size or ran out.
pub fn deal(state: Option<Deal>, n: usize, rng: &mut PyRandom) -> Option<(usize, Deal)> {
    let mut st = match state {
        Some(s) if s.n == n && !s.order.is_empty() => s,
        _ => {
            let mut order: Vec<usize> = (0..n).collect();
            rng.shuffle(&mut order);
            Deal { n, order }
        }
    };
    let i = st.order.pop()?;
    Some((i, st))
}

/// One `fun` draw: the deck (`only`, or by odds over the decks that have
/// cards and a positive weight), then up to 12 deals from it, skipping
/// flashcards whose doc changed. `sizes` gives each deck's card count,
/// `weights` the odds, `deals` the decks' deals (updated in place) and
/// `shown(deck, index)` whether a card may be shown.
pub fn draw(
    sizes: &BTreeMap<String, usize>,
    weights: &BTreeMap<String, f64>,
    only: Option<&str>,
    deals: &mut BTreeMap<String, Deal>,
    shown: &dyn Fn(&str, usize) -> bool,
    rng: &mut PyRandom,
) -> Option<(String, usize)> {
    let size = |d: &str| sizes.get(d).copied().unwrap_or(0);
    let w = |d: &str| weights.get(d).copied().unwrap_or(0.0);
    let live: Vec<&str> = fun_decks()
        .filter(|d| size(d) > 0 && (only == Some(*d) || (only.is_none() && w(d) > 0.0)))
        .collect();
    if live.is_empty() {
        return None;
    }
    let deck = if let Some(d) = only {
        d.to_owned()
    } else {
        let ws: Vec<f64> = live.iter().map(|d| w(d)).collect();
        live[rng.choice_weighted(&ws)?].to_owned()
    };
    let n = size(&deck);
    for _ in 0..n.min(12) {
        let (i, st) = deal(deals.remove(&deck), n, rng)?;
        deals.insert(deck.clone(), st);
        if deck != "card" || shown(&deck, i) {
            return Some((deck, i));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mersenne_twister_matches_cpython_seed_42() {
        // python3 -c "import random; random.seed(42); print(random.random(), random.getrandbits(32))"
        let mut r = PyRandom::new(42);
        assert!((r.random() - 0.639_426_798_457_883_7).abs() < 1e-16);
        let mut r = PyRandom::new(42);
        r.random();
        assert_eq!(r.getrandbits(32), 107_420_369);
        // random.seed(2**40 + 5): a seed wider than 32 bits
        let mut r = PyRandom::new((1 << 40) + 5);
        assert!((r.random() - 0.504_380_297_041_844_3).abs() < 1e-16);
    }

    #[test]
    fn shuffle_and_choice_match_cpython() {
        // python3 -c "import random; random.seed(7); x=list(range(10)); random.shuffle(x); print(x)"
        let mut r = PyRandom::new(7);
        let mut x: Vec<u32> = (0..10).collect();
        r.shuffle(&mut x);
        assert_eq!(x, vec![8, 3, 1, 4, 7, 0, 9, 6, 2, 5]);
        // random.seed(3); random.choices("abc", weights=[4,1,1]); random.random()
        let mut r = PyRandom::new(3);
        assert_eq!(r.choice_weighted(&[4.0, 1.0, 1.0]), Some(0));
        assert!((r.random() - 0.544_229_225_295_951_9).abs() < 1e-16);
    }

    #[test]
    fn tiers_limit_mind_cards() {
        let card = |t: &str| Json::parse(t).unwrap();
        let max = tier_rank(DEFAULT_MAX_TIER).unwrap();
        assert!(within_tier(&card("{}"), max));
        assert!(within_tier(&card(r#"{"tier":"deep-cut"}"#), max));
        assert!(!within_tier(&card(r#"{"tier":"spicy"}"#), max));
        assert!(!within_tier(&card(r#"{"tier":"loud"}"#), TIERS.len()));
        assert!(within_tier(
            &card(r#"{"tier":"scorching"}"#),
            TIERS.len() - 1
        ));
    }

    #[test]
    fn packs_without_a_version_still_read() {
        let p: Pack = serde_json::from_str(r#"{"kind":"custom","items":[{"name":"x"}]}"#).unwrap();
        assert_eq!(p.deck(), Some("custom"));
        assert_eq!(p.schema_version, None);
        let p: Pack = serde_json::from_str(r#"{"kind":"fresh","items":[]}"#).unwrap();
        assert_eq!(p.deck(), None);
    }
}
