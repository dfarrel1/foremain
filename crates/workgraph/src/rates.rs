//! Prior rates of the failures runtime behaviours cause (docs/workgraph.md,
//! "Rate priors"; docs/workgraph-runtime-priors.md, section 4): one gamma
//! distribution per behaviour and unit of exposure, read from the runtime
//! priors catalog's hazards and weighted by how recently, and on which
//! version, the behaviour was verified.

use std::collections::BTreeMap;

use foremain_core::runtime_priors::{self, Basis, Catalog, Entry, Hazard};

/// A gamma distribution over a rate: shape `alpha`, rate `beta` in units of
/// exposure. Its mean is `alpha / beta` occurrences per unit.
#[derive(Debug, Clone, Copy, PartialEq)]
#[must_use]
pub struct Gamma {
    /// Shape: the occurrences the distribution counts as.
    pub alpha: f64,
    /// Rate: the exposure the distribution counts as.
    pub beta: f64,
}

impl Gamma {
    /// The prior a hazard states. A measured rate is worth its count over
    /// its exposure (half an occurrence when none was counted); an assumed
    /// rate is worth one occurrence.
    pub fn of(h: &Hazard) -> Gamma {
        match (h.basis, h.count, h.exposure) {
            (Basis::Measured, Some(k), Some(t)) => Gamma {
                alpha: k.max(0.5),
                beta: t,
            },
            _ => Gamma {
                alpha: 1.0,
                beta: 1.0 / h.rate,
            },
        }
    }

    /// The same mean, worth `w` times the evidence.
    pub fn scaled(self, w: f64) -> Gamma {
        Gamma {
            alpha: self.alpha * w,
            beta: self.beta * w,
        }
    }

    /// The mean rate, occurrences per unit.
    pub fn mean(&self) -> f64 {
        self.alpha / self.beta
    }

    /// The posterior after `k` occurrences in `exposure` units.
    pub fn update(self, k: f64, exposure: f64) -> Gamma {
        Gamma {
            alpha: self.alpha + k,
            beta: self.beta + exposure,
        }
    }

    /// The probability of at least one occurrence in `exposure` units, the
    /// rate itself uncertain: `1 − (β / (β + t))^α`.
    pub fn p_any(&self, exposure: f64) -> f64 {
        if exposure <= 0.0 {
            return 0.0;
        }
        let ln_keep = (-exposure / (self.beta + exposure)).ln_1p();
        -(self.alpha * ln_keep).exp_m1()
    }
}

/// One behaviour's prior rate per unit of exposure.
#[derive(Debug, Clone, PartialEq)]
pub struct Rate {
    /// The behaviour ID (`A1`).
    pub id: String,
    /// The unit of exposure (`session_hour`).
    pub per: String,
    /// The weight the catalog's prior was scaled by, above 0 and at most 1.
    pub weight: f64,
    /// The weighted prior.
    pub prior: Gamma,
}

/// Every behaviour's prior rate, by behaviour and unit.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Rates(BTreeMap<(String, String), Rate>);

impl Rates {
    /// The rates of `catalog` on day `today` (days since 1970-01-01).
    ///
    /// A behaviour weighs as much as its best entry: `Catalog::weight`,
    /// which halves every 30 days since verification, drops to a quarter
    /// when `version_same` says the component changed since, and is zero
    /// for a drifted or never-verified entry. A behaviour of weight zero has
    /// no rate: decisions that need it fall back to the duration model alone.
    pub fn load(catalog: &Catalog, today: i64, version_same: impl Fn(&Entry) -> bool) -> Rates {
        let mut out = BTreeMap::new();
        for h in &catalog.hazards {
            let weight = catalog
                .entries
                .iter()
                .filter(|e| e.id == h.id)
                .map(|e| Catalog::weight(e, today, version_same(e)))
                .fold(0.0, f64::max);
            if weight > 0.0 {
                out.insert(
                    (h.id.clone(), h.per.clone()),
                    Rate {
                        id: h.id.clone(),
                        per: h.per.clone(),
                        weight,
                        prior: Gamma::of(h).scaled(weight),
                    },
                );
            }
        }
        Rates(out)
    }

    /// The rates of the catalog this release ships, on day `today`, with no
    /// version known to have changed.
    pub fn bundled(today: i64) -> Result<Rates, String> {
        let c = runtime_priors::parse(runtime_priors::BUNDLED)?;
        Ok(Rates::load(&c, today, |_| true))
    }

    /// The rate of behaviour `id` per unit `per`.
    pub fn get(&self, id: &str, per: &str) -> Option<&Rate> {
        self.0.get(&(id.to_string(), per.to_string()))
    }

    /// Every rate, by behaviour then unit.
    pub fn iter(&self) -> impl Iterator<Item = &Rate> {
        self.0.values()
    }

    /// How many rates there are.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use foremain_core::runtime_priors::{date_days, parse};

    fn day(d: &str) -> i64 {
        date_days(d).unwrap()
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() <= 1e-9 * a.abs().max(b.abs()).max(1.0)
    }

    /// A catalog with A1 (measured, two entries) and B2 (assumed).
    fn catalog(a1_states: &[(&str, &str)], b2_verified: &str) -> Catalog {
        let a1: Vec<String> = a1_states
            .iter()
            .map(|(at, state)| {
                format!(
                    r#"{{"id": "A1", "component": "claude-code", "verified_at": "{at}", "verified_by": "doc", "claim": "x", "state": "{state}"}}"#
                )
            })
            .collect();
        let text = format!(
            r#"{{"schema_version": 1,
              "components": [{{"name": "claude-code", "owner": "vendor"}}],
              "entries": [{}, {{"id": "B2", "component": "claude-code", "verified_at": "{b2_verified}", "verified_by": "doc", "claim": "y", "state": "current"}}],
              "hazards": [
                {{"id": "A1", "per": "session_hour", "rate": 0.01828, "basis": "measured", "count": 71.0, "exposure": 3883.0}},
                {{"id": "B2", "per": "background_task", "rate": 0.05, "basis": "assumed"}}
              ]}}"#,
            a1.join(", ")
        );
        parse(&text).unwrap()
    }

    #[test]
    fn the_bundled_catalog_loads_measured_and_assumed_rates() {
        let r = Rates::bundled(day("2026-12-08")).unwrap();
        let a1 = r.get("A1", "session_hour").unwrap();
        assert!(close(a1.weight, 1.0));
        assert_eq!(
            a1.prior,
            Gamma {
                alpha: 71.0,
                beta: 3883.0
            }
        );
        let b2 = r.get("B2", "background_task").unwrap();
        assert!(close(b2.prior.mean(), 0.05) && close(b2.prior.alpha, 1.0));
        let e1 = r.get("E1", "session_hour").unwrap();
        assert!(close(e1.prior.mean(), a1.prior.mean()));
        // A behaviour no entry has verified carries no rate.
        assert!(r.get("H3", "pr").is_none());
        assert!(r.len() > 50, "{} rates", r.len());
    }

    #[test]
    fn a_month_since_verification_halves_the_weight_and_keeps_the_mean() {
        let c = catalog(&[("2026-11-08", "current")], "2026-11-08");
        let fresh = Rates::load(&c, day("2026-11-08"), |_| true);
        let month = Rates::load(&c, day("2026-12-08"), |_| true);
        let (f, m) = (
            fresh.get("A1", "session_hour").unwrap(),
            month.get("A1", "session_hour").unwrap(),
        );
        assert!(close(m.weight, 0.5));
        assert!(close(m.prior.alpha, 35.5) && close(m.prior.beta, 1941.5));
        assert!(close(m.prior.mean(), f.prior.mean()));
    }

    #[test]
    fn a_version_change_quarters_the_weight() {
        let c = catalog(&[("2026-12-08", "current")], "2026-12-08");
        let r = Rates::load(&c, day("2026-12-08"), |e| e.id != "A1");
        assert!(close(r.get("A1", "session_hour").unwrap().weight, 0.25));
        assert!(close(r.get("B2", "background_task").unwrap().weight, 1.0));
    }

    #[test]
    fn a_drifted_behaviour_has_no_rate_unless_another_entry_holds() {
        let only_drifted = catalog(&[("2026-12-08", "drifted")], "2026-12-08");
        let r = Rates::load(&only_drifted, day("2026-12-08"), |_| true);
        assert!(r.get("A1", "session_hour").is_none());
        assert!(r.get("B2", "background_task").is_some());

        let one_holds = catalog(
            &[("2026-12-08", "drifted"), ("2026-11-08", "current")],
            "2026-12-08",
        );
        let r = Rates::load(&one_holds, day("2026-12-08"), |_| true);
        assert!(close(r.get("A1", "session_hour").unwrap().weight, 0.5));
    }

    #[test]
    fn observations_update_in_closed_form() {
        let g = Gamma {
            alpha: 2.0,
            beta: 10.0,
        };
        assert_eq!(
            g.update(3.0, 5.0),
            Gamma {
                alpha: 5.0,
                beta: 15.0
            }
        );
        // An assumed prior moves further on the same evidence than a
        // measured one with the same mean.
        let assumed = Gamma::of(&parse_hazard(r#""rate": 0.1, "basis": "assumed""#));
        let measured = Gamma::of(&parse_hazard(
            r#""rate": 0.1, "basis": "measured", "count": 50.0, "exposure": 500.0"#,
        ));
        assert!(close(assumed.mean(), measured.mean()));
        assert!(assumed.update(5.0, 10.0).mean() > measured.update(5.0, 10.0).mean() + 0.1);
    }

    #[test]
    fn the_chance_of_an_occurrence_grows_with_exposure() {
        let g = Gamma {
            alpha: 2.0,
            beta: 10.0,
        };
        assert!(close(g.p_any(10.0), 0.75));
        assert_eq!(g.p_any(0.0), 0.0);
        let mut last = 0.0;
        for t in [0.5, 1.0, 5.0, 50.0, 500.0] {
            let p = g.p_any(t);
            assert!(p > last && p < 1.0, "{t}: {p}");
            last = p;
        }
        // A rate known precisely gives the Poisson answer.
        let sharp = Gamma {
            alpha: 1e7,
            beta: 1e9,
        };
        assert!((sharp.p_any(30.0) - (1.0 - (-0.3f64).exp())).abs() < 1e-6);
    }

    fn parse_hazard(fields: &str) -> Hazard {
        serde_json::from_str(&format!(r#"{{"id": "A1", "per": "run", {fields}}}"#)).unwrap()
    }
}
