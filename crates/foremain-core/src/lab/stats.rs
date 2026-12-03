//! The statistics of `docs/experiments.md` 5: means with stratified bootstrap
//! intervals, the difference between two arms with its interval, Hedges' g,
//! a permutation test within strata, and the Holm–Bonferroni correction. All
//! random draws come from a seed, so the same data gives the same numbers.

#![allow(clippy::cast_precision_loss)]

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::rng::Rng;

/// One observation: its stratum (the task) and its value.
pub type Obs = (String, f64);

/// Arithmetic mean; NaN for no values.
pub fn mean(xs: &[f64]) -> f64 {
    if xs.is_empty() {
        return f64::NAN;
    }
    xs.iter().sum::<f64>() / xs.len() as f64
}

/// Sample standard deviation; 0 for fewer than two values.
pub fn sd(xs: &[f64]) -> f64 {
    if xs.len() < 2 {
        return 0.0;
    }
    let m = mean(xs);
    (xs.iter().map(|x| (x - m).powi(2)).sum::<f64>() / (xs.len() - 1) as f64).sqrt()
}

/// Hedges' g of `b` against `a` (positive when `b` is larger); 0 when the
/// pooled deviation is 0.
pub fn hedges_g(a: &[f64], b: &[f64]) -> f64 {
    let (na, nb) = (a.len() as f64, b.len() as f64);
    if na + nb < 3.0 {
        return 0.0;
    }
    let pooled =
        (((na - 1.0) * sd(a).powi(2) + (nb - 1.0) * sd(b).powi(2)) / (na + nb - 2.0)).sqrt();
    if pooled == 0.0 {
        return 0.0;
    }
    let j = 1.0 - 3.0 / (4.0 * (na + nb) - 9.0);
    (mean(b) - mean(a)) / pooled * j
}

/// Linear-interpolated quantile of sorted values.
pub fn quantile(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    let pos = q * (sorted.len() - 1) as f64;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let lo = pos.floor() as usize;
    let hi = (lo + 1).min(sorted.len() - 1);
    sorted[lo] + (sorted[hi] - sorted[lo]) * (pos - lo as f64)
}

fn by_stratum(xs: &[Obs]) -> BTreeMap<&str, Vec<f64>> {
    let mut m: BTreeMap<&str, Vec<f64>> = BTreeMap::new();
    for (s, v) in xs {
        m.entry(s.as_str()).or_default().push(*v);
    }
    m
}

fn resample(groups: &BTreeMap<&str, Vec<f64>>, rng: &mut Rng) -> Vec<f64> {
    let mut out = Vec::new();
    for v in groups.values() {
        for _ in 0..v.len() {
            out.push(v[rng.below(v.len())]);
        }
    }
    out
}

fn values(xs: &[Obs]) -> Vec<f64> {
    xs.iter().map(|(_, v)| *v).collect()
}

fn ci(mut draws: Vec<f64>) -> (f64, f64) {
    draws.retain(|d| d.is_finite());
    draws.sort_by(f64::total_cmp);
    (quantile(&draws, 0.025), quantile(&draws, 0.975))
}

/// Mean with a 95 percent percentile bootstrap interval, resampled within
/// strata.
pub fn mean_ci(xs: &[Obs], iters: usize, seed: u64) -> (f64, (f64, f64)) {
    let g = by_stratum(xs);
    let mut rng = Rng::new(seed);
    let draws = (0..iters).map(|_| mean(&resample(&g, &mut rng))).collect();
    (mean(&values(xs)), ci(draws))
}

/// A two-arm comparison of one metric.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Comparison {
    /// Observations in the baseline arm.
    pub n_a: usize,
    /// Observations in the compared arm.
    pub n_b: usize,
    /// Baseline mean.
    pub mean_a: f64,
    /// Compared mean.
    pub mean_b: f64,
    /// `mean_b - mean_a`.
    pub diff: f64,
    /// Its 95 percent bootstrap interval.
    pub diff_ci: (f64, f64),
    /// Hedges' g.
    pub g: f64,
    /// Its 95 percent bootstrap interval.
    pub g_ci: (f64, f64),
    /// Two-sided permutation p within strata.
    pub p: f64,
    /// Holm-adjusted p over the family (set by [`holm_in_place`]).
    pub p_holm: f64,
}

/// Compare arm `b` with baseline `a`.
pub fn compare(a: &[Obs], b: &[Obs], iters: usize, seed: u64) -> Comparison {
    let (va, vb) = (values(a), values(b));
    let (ga, gb) = (by_stratum(a), by_stratum(b));
    let mut rng = Rng::new(seed);
    let mut diffs = Vec::with_capacity(iters);
    let mut gs = Vec::with_capacity(iters);
    for _ in 0..iters {
        let (ra, rb) = (resample(&ga, &mut rng), resample(&gb, &mut rng));
        diffs.push(mean(&rb) - mean(&ra));
        gs.push(hedges_g(&ra, &rb));
    }
    let p = permutation_p(a, b, iters, seed ^ 0x5bd1_e995);
    Comparison {
        n_a: a.len(),
        n_b: b.len(),
        mean_a: mean(&va),
        mean_b: mean(&vb),
        diff: mean(&vb) - mean(&va),
        diff_ci: ci(diffs),
        g: hedges_g(&va, &vb),
        g_ci: ci(gs),
        p,
        p_holm: p,
    }
}

/// Two-sided permutation test of the difference in means, shuffling arm
/// labels within each stratum. Returns (exceedances + 1) / (iters + 1).
pub fn permutation_p(a: &[Obs], b: &[Obs], iters: usize, seed: u64) -> f64 {
    let observed = (mean(&values(b)) - mean(&values(a))).abs();
    if !observed.is_finite() {
        return 1.0;
    }
    // Per stratum: pooled values and how many belong to `a`.
    let mut strata: BTreeMap<&str, (Vec<f64>, usize)> = BTreeMap::new();
    for (s, v) in a {
        let e = strata.entry(s.as_str()).or_default();
        e.0.push(*v);
        e.1 += 1;
    }
    for (s, v) in b {
        strata.entry(s.as_str()).or_default().0.push(*v);
    }
    let (na, nb) = (a.len() as f64, b.len() as f64);
    let mut rng = Rng::new(seed);
    let mut exceed = 0usize;
    for _ in 0..iters {
        let (mut sa, mut sb) = (0.0, 0.0);
        for (pool, k) in strata.values_mut() {
            rng.shuffle(pool);
            sa += pool[..*k].iter().sum::<f64>();
            sb += pool[*k..].iter().sum::<f64>();
        }
        if (sb / nb - sa / na).abs() >= observed - 1e-12 {
            exceed += 1;
        }
    }
    (exceed as f64 + 1.0) / (iters as f64 + 1.0)
}

/// Holm–Bonferroni adjusted p values, in the input order.
pub fn holm(ps: &[f64]) -> Vec<f64> {
    let m = ps.len();
    let mut idx: Vec<usize> = (0..m).collect();
    idx.sort_by(|&i, &j| ps[i].total_cmp(&ps[j]));
    let mut out = vec![0.0; m];
    let mut running: f64 = 0.0;
    for (rank, &i) in idx.iter().enumerate() {
        let adj = ((m - rank) as f64 * ps[i]).min(1.0);
        running = running.max(adj);
        out[i] = running;
    }
    out
}

/// Set `p_holm` across a family of comparisons.
pub fn holm_in_place(family: &mut [&mut Comparison]) {
    let ps: Vec<f64> = family.iter().map(|c| c.p).collect();
    for (c, p) in family.iter_mut().zip(holm(&ps)) {
        c.p_holm = p;
    }
}

/// Runs per arm to detect a standardized difference `d` with power `power` at
/// two-sided level `alpha`, by the normal approximation.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub fn n_per_arm(d: f64, alpha: f64, power: f64) -> u32 {
    let za = inv_norm(1.0 - alpha / 2.0);
    let zb = inv_norm(power);
    (2.0 * (za + zb).powi(2) / (d * d)).ceil() as u32
}

/// Inverse standard normal CDF (Acklam's rational approximation, relative
/// error below 1.2e-9).
pub fn inv_norm(p: f64) -> f64 {
    const A: [f64; 6] = [
        -3.969_683_028_665_376e1,
        2.209_460_984_245_205e2,
        -2.759_285_104_469_687e2,
        1.383_577_518_672_69e2,
        -3.066_479_806_614_716e1,
        2.506_628_277_459_239,
    ];
    const B: [f64; 5] = [
        -5.447_609_879_822_406e1,
        1.615_858_368_580_409e2,
        -1.556_989_798_598_866e2,
        6.680_131_188_771_972e1,
        -1.328_068_155_288_572e1,
    ];
    const C: [f64; 6] = [
        -7.784_894_002_430_293e-3,
        -3.223_964_580_411_365e-1,
        -2.400_758_277_161_838,
        -2.549_732_539_343_734,
        4.374_664_141_464_968,
        2.938_163_982_698_783,
    ];
    const D: [f64; 4] = [
        7.784_695_709_041_462e-3,
        3.224_671_290_700_398e-1,
        2.445_134_137_142_996,
        3.754_408_661_907_416,
    ];
    let pl = 0.024_25;
    if p < pl {
        let q = (-2.0 * p.ln()).sqrt();
        (((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5])
            / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    } else if p <= 1.0 - pl {
        let q = p - 0.5;
        let r = q * q;
        (((((A[0] * r + A[1]) * r + A[2]) * r + A[3]) * r + A[4]) * r + A[5]) * q
            / (((((B[0] * r + B[1]) * r + B[2]) * r + B[3]) * r + B[4]) * r + 1.0)
    } else {
        -inv_norm(1.0 - p)
    }
}

#[cfg(test)]
#[allow(clippy::float_cmp)]
mod tests {
    use super::*;

    fn obs(s: &str, xs: &[f64]) -> Vec<Obs> {
        xs.iter().map(|x| (s.to_string(), *x)).collect()
    }

    #[test]
    fn hedges_g_known_value() {
        // Means 2 and 5, both sd 1, J = 1 - 3/15 = 0.8.
        assert!((hedges_g(&[1.0, 2.0, 3.0], &[4.0, 5.0, 6.0]) - 2.4).abs() < 1e-12);
        assert_eq!(hedges_g(&[1.0, 1.0], &[1.0, 1.0]), 0.0);
    }

    #[test]
    fn holm_known_values() {
        let adj = holm(&[0.01, 0.04, 0.03, 0.005]);
        let want = [0.03, 0.06, 0.06, 0.02];
        for (a, w) in adj.iter().zip(want) {
            assert!((a - w).abs() < 1e-12, "{adj:?}");
        }
        assert_eq!(holm(&[0.9, 0.8]), vec![1.0, 1.0]);
        assert_eq!(holm(&[0.2, 0.01]), vec![0.2, 0.02]);
    }

    #[test]
    fn quantiles_interpolate() {
        let v = [0.0, 10.0];
        assert_eq!(quantile(&v, 0.5), 5.0);
        assert_eq!(quantile(&v, 0.0), 0.0);
        assert_eq!(quantile(&[3.0], 0.9), 3.0);
    }

    #[test]
    fn constant_shift_has_a_degenerate_interval() {
        let a: Vec<Obs> = ["t1", "t2"]
            .iter()
            .flat_map(|s| obs(s, &[0.0, 0.0, 0.0]))
            .collect();
        let b: Vec<Obs> = ["t1", "t2"]
            .iter()
            .flat_map(|s| obs(s, &[1.0, 1.0, 1.0]))
            .collect();
        let c = compare(&a, &b, 2000, 1);
        assert_eq!(c.diff, 1.0);
        assert_eq!(c.diff_ci, (1.0, 1.0));
        assert!(c.p < 0.05, "p = {}", c.p);
    }

    #[test]
    fn same_distribution_is_not_significant_and_interval_covers_zero() {
        let mut r = Rng::new(9);
        let a: Vec<Obs> = (0..40)
            .map(|i| (format!("t{}", i % 4), r.next_f64()))
            .collect();
        let b: Vec<Obs> = (0..40)
            .map(|i| (format!("t{}", i % 4), r.next_f64()))
            .collect();
        let c = compare(&a, &b, 4000, 2);
        assert!(c.p > 0.05, "p = {}", c.p);
        assert!(c.diff_ci.0 < 0.0 && c.diff_ci.1 > 0.0, "{:?}", c.diff_ci);
    }

    #[test]
    fn same_seed_same_numbers() {
        let a = obs("t", &[0.1, 0.5, 0.9, 0.3]);
        let b = obs("t", &[0.6, 0.8, 0.7, 1.0]);
        assert_eq!(compare(&a, &b, 1000, 5), compare(&a, &b, 1000, 5));
    }

    #[test]
    fn permutation_respects_strata() {
        // The arms differ only by stratum mix; within strata they are equal.
        let a: Vec<Obs> = obs("easy", &[1.0, 1.0, 1.0])
            .into_iter()
            .chain(obs("hard", &[0.0]))
            .collect();
        let b: Vec<Obs> = obs("easy", &[1.0])
            .into_iter()
            .chain(obs("hard", &[0.0, 0.0, 0.0]))
            .collect();
        assert_eq!(permutation_p(&a, &b, 500, 3), 1.0);
    }

    #[test]
    fn sample_size_matches_the_textbook() {
        // d = 0.5, alpha 0.05, power 0.8: 63 by the normal approximation.
        assert_eq!(n_per_arm(0.5, 0.05, 0.8), 63);
        assert!((inv_norm(0.975) - 1.959_964).abs() < 1e-5);
        assert!((inv_norm(0.01) + 2.326_348).abs() < 1e-5);
    }

    #[test]
    fn mean_interval_brackets_the_mean() {
        let xs = obs("t", &[1.0, 2.0, 3.0, 4.0, 5.0]);
        let (m, (lo, hi)) = mean_ci(&xs, 2000, 4);
        assert_eq!(m, 3.0);
        assert!(lo < 3.0 && hi > 3.0);
    }
}
