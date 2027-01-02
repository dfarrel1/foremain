//! The duration model (docs/workgraph.md): durations of one kind are
//! log-normal with an unknown mean and variance, a normal-inverse-gamma
//! prior over them, updated in closed form by samples. The predictive
//! distribution of the next duration is a Student-t on the log scale.
//!
//! Small, self-contained numerics: a seeded generator (`SplitMix64`),
//! normal (Box–Muller), gamma (Marsaglia–Tsang), ln-gamma (Lanczos), the
//! regularized incomplete beta and the Student-t distribution.

/// A seeded pseudo-random generator (`SplitMix64`).
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    /// A generator from a seed; the same seed gives the same sequence.
    pub fn new(seed: u64) -> Rng {
        Rng(seed)
    }

    /// The next 64 random bits.
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in the open interval (0, 1).
    #[allow(clippy::cast_precision_loss)]
    pub fn uniform(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }

    /// Standard normal (Box–Muller).
    pub fn normal(&mut self) -> f64 {
        let (u1, u2) = (self.uniform(), self.uniform());
        (-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos()
    }

    /// Gamma with this shape and scale 1 (Marsaglia–Tsang).
    #[allow(clippy::many_single_char_names)]
    pub fn gamma(&mut self, shape: f64) -> f64 {
        if shape < 1.0 {
            return self.gamma(shape + 1.0) * self.uniform().powf(1.0 / shape);
        }
        let d = shape - 1.0 / 3.0;
        let c = 1.0 / (9.0 * d).sqrt();
        loop {
            let x = self.normal();
            let v = (1.0 + c * x).powi(3);
            if v <= 0.0 {
                continue;
            }
            let u = self.uniform();
            if u.ln() < 0.5 * x * x + d - d * v + d * v.ln() {
                return d * v;
            }
        }
    }

    /// Student-t with `df` degrees of freedom.
    pub fn student_t(&mut self, df: f64) -> f64 {
        let chi2 = 2.0 * self.gamma(df / 2.0);
        self.normal() / (chi2 / df).sqrt()
    }
}

/// ln Γ(x) for x > 0 (Lanczos, g = 7).
pub fn ln_gamma(x: f64) -> f64 {
    const C: [f64; 9] = [
        0.999_999_999_999_809_9,
        676.520_368_121_885_1,
        -1_259.139_216_722_402_8,
        771.323_428_777_653_1,
        -176.615_029_162_140_6,
        12.507_343_278_686_905,
        -0.138_571_095_265_720_12,
        9.984_369_578_019_572e-6,
        1.505_632_735_149_311_6e-7,
    ];
    if x < 0.5 {
        // Reflection.
        let pi = std::f64::consts::PI;
        return (pi / (pi * x).sin()).ln() - ln_gamma(1.0 - x);
    }
    let x = x - 1.0;
    let mut a = C[0];
    let t = x + 7.5;
    for (i, c) in C.iter().enumerate().skip(1) {
        #[allow(clippy::cast_precision_loss)]
        let k = i as f64;
        a += c / (x + k);
    }
    0.5 * std::f64::consts::TAU.ln() + (x + 0.5) * t.ln() - t + a.ln()
}

/// The continued fraction of the incomplete beta (modified Lentz).
#[allow(clippy::many_single_char_names)]
fn beta_cf(a: f64, b: f64, x: f64) -> f64 {
    const TINY: f64 = 1e-300;
    let (qab, qap, qam) = (a + b, a + 1.0, a - 1.0);
    let mut c = 1.0;
    let mut d = 1.0 - qab * x / qap;
    if d.abs() < TINY {
        d = TINY;
    }
    d = 1.0 / d;
    let mut h = d;
    for m in 1..300 {
        let m = f64::from(m);
        let m2 = 2.0 * m;
        let aa = m * (b - m) * x / ((qam + m2) * (a + m2));
        d = 1.0 + aa * d;
        if d.abs() < TINY {
            d = TINY;
        }
        c = 1.0 + aa / c;
        if c.abs() < TINY {
            c = TINY;
        }
        d = 1.0 / d;
        h *= d * c;
        let aa = -(a + m) * (qab + m) * x / ((a + m2) * (qap + m2));
        d = 1.0 + aa * d;
        if d.abs() < TINY {
            d = TINY;
        }
        c = 1.0 + aa / c;
        if c.abs() < TINY {
            c = TINY;
        }
        d = 1.0 / d;
        let del = d * c;
        h *= del;
        if (del - 1.0).abs() < 1e-14 {
            break;
        }
    }
    h
}

/// The regularized incomplete beta `I_x(a, b)`.
pub fn inc_beta(a: f64, b: f64, x: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let front =
        (ln_gamma(a + b) - ln_gamma(a) - ln_gamma(b) + a * x.ln() + b * (1.0 - x).ln()).exp();
    if x < (a + 1.0) / (a + b + 2.0) {
        front * beta_cf(a, b, x) / a
    } else {
        1.0 - front * beta_cf(b, a, 1.0 - x) / b
    }
}

/// P(T > t) for a Student-t with `df` degrees of freedom; accurate in the
/// upper tail.
pub fn t_sf(t: f64, df: f64) -> f64 {
    let tail = 0.5 * inc_beta(df / 2.0, 0.5, df / (df + t * t));
    if t >= 0.0 { tail } else { 1.0 - tail }
}

/// The t with `t_sf(t, df) == s`, by bisection.
pub fn t_isf(s: f64, df: f64) -> f64 {
    if s <= 0.0 {
        return f64::INFINITY;
    }
    if s >= 1.0 {
        return f64::NEG_INFINITY;
    }
    let (mut lo, mut hi) = (-1.0, 1.0);
    while t_sf(lo, df) < s {
        lo *= 2.0;
    }
    while t_sf(hi, df) > s {
        hi *= 2.0;
        if hi > 1e12 {
            return hi;
        }
    }
    for _ in 0..80 {
        let mid = f64::midpoint(lo, hi);
        if t_sf(mid, df) > s {
            lo = mid;
        } else {
            hi = mid;
        }
        if hi - lo < 1e-10 * (1.0 + mid.abs()) {
            break;
        }
    }
    f64::midpoint(lo, hi)
}

/// The 90th percentile of the standard normal.
const NORMAL_P90: f64 = 1.281_551_565_544_6;

/// The posterior of one kind's log-durations: normal-inverse-gamma over
/// the mean and variance, and its Student-t predictive.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fit {
    /// Centre of the mean.
    pub mu: f64,
    /// Observations the mean counts as.
    pub kappa: f64,
    /// Shape of the variance.
    pub alpha: f64,
    /// Scale of the variance.
    pub beta: f64,
    /// Real samples seen.
    pub n: usize,
}

impl Fit {
    /// The prior from a median and a 90th percentile (seconds), counting
    /// as `weight` observations. The spread is set so that the prior's own
    /// predictive distribution has exactly this median and P90.
    pub fn prior(median: f64, p90: f64, weight: f64) -> Fit {
        Fit::around(median.max(1.0), p90, weight)
    }

    /// [`Fit::prior`] for amounts that are not seconds: a median below 1 is
    /// kept as it is.
    pub fn around(median: f64, p90: f64, weight: f64) -> Fit {
        Self::weighing(median, p90, weight.max(0.1))
    }

    /// The same prior counting as `weight`, however little: one measured
    /// run at the weight its age leaves it.
    pub fn weighing(median: f64, p90: f64, weight: f64) -> Fit {
        let w = weight.max(1e-9);
        let mu = median.max(f64::MIN_POSITIVE).ln();
        let kappa = w;
        // One more than half the weight: the predictive t then has at least
        // four degrees of freedom, so its variance is finite before any history.
        let alpha = w / 2.0 + 1.0;
        let spread = (p90.max(median * 1.001).ln() - mu).max(1e-3);
        // Predictive scale s with s * t_{2a}(0.9) = spread; the predictive
        // scale is sqrt(beta (kappa + 1) / (alpha kappa)).
        let s = spread / t_isf(0.1, 2.0 * alpha);
        let beta = s * s * alpha * kappa / (kappa + 1.0);
        Fit {
            mu,
            kappa,
            alpha,
            beta,
            n: 0,
        }
    }

    /// The posterior after these samples (seconds; non-positive ones are
    /// skipped).
    #[must_use]
    pub fn update(&self, samples: &[f64]) -> Fit {
        let pairs: Vec<(f64, f64)> = samples.iter().map(|s| (*s, 1.0)).collect();
        self.update_weighted(&pairs)
    }

    /// The posterior after these `(seconds, weight)` samples: a sample of
    /// weight `w` counts as `w` observations, so the posterior's mean and
    /// spread follow the heavier samples, and a total weight below the
    /// number of samples leaves it as uncertain as that many observations.
    /// Non-positive durations and weights are skipped.
    #[must_use]
    pub fn update_weighted(&self, samples: &[(f64, f64)]) -> Fit {
        let xs: Vec<(f64, f64)> = samples
            .iter()
            .filter(|(s, w)| s.is_finite() && *s > 0.0 && w.is_finite() && *w > 0.0)
            .map(|(s, w)| (s.ln(), *w))
            .collect();
        if xs.is_empty() {
            return *self;
        }
        let n: f64 = xs.iter().map(|(_, w)| w).sum();
        let mean = xs.iter().map(|(x, w)| w * x).sum::<f64>() / n;
        let ss: f64 = xs.iter().map(|(x, w)| w * (x - mean).powi(2)).sum();
        let kappa = self.kappa + n;
        Fit {
            mu: (self.kappa * self.mu + n * mean) / kappa,
            kappa,
            alpha: self.alpha + n / 2.0,
            beta: self.beta + ss / 2.0 + self.kappa * n * (mean - self.mu).powi(2) / (2.0 * kappa),
            n: self.n + xs.len(),
        }
    }

    /// Degrees of freedom of the predictive Student-t.
    pub fn df(&self) -> f64 {
        2.0 * self.alpha
    }

    /// Scale of the predictive Student-t on the log scale.
    pub fn scale(&self) -> f64 {
        (self.beta * (self.kappa + 1.0) / (self.alpha * self.kappa)).sqrt()
    }

    /// The probability that a duration exceeds `t` seconds.
    pub fn survival(&self, t: f64) -> f64 {
        if t <= 0.0 {
            return 1.0;
        }
        t_sf((t.ln() - self.mu) / self.scale(), self.df())
    }

    /// The duration (seconds) below which a share `p` of durations fall.
    pub fn quantile(&self, p: f64) -> f64 {
        self.isf(1.0 - p)
    }

    /// The mean of the log-normal that has this predictive median and P90.
    /// The predictive itself is a log-t, whose mean is infinite.
    pub fn mean(&self) -> f64 {
        let median = self.quantile(0.5);
        let sigma = (self.quantile(0.9) / median).ln() / NORMAL_P90;
        median * (sigma * sigma / 2.0).exp()
    }

    /// The duration exceeded with probability `s`.
    fn isf(&self, s: f64) -> f64 {
        (self.mu + self.scale() * t_isf(s, self.df())).exp()
    }

    /// One random duration.
    pub fn draw(&self, rng: &mut Rng) -> f64 {
        (self.mu + self.scale() * rng.student_t(self.df())).exp()
    }

    /// One random duration, given that it exceeds `elapsed` seconds.
    pub fn draw_after(&self, rng: &mut Rng, elapsed: f64) -> f64 {
        if elapsed <= 0.0 {
            return self.draw(rng);
        }
        let s = self.survival(elapsed);
        if s > 0.25 {
            // Rejection: at most a few tries on average.
            for _ in 0..32 {
                let d = self.draw(rng);
                if d > elapsed {
                    return d;
                }
            }
        }
        // Inverse transform over the tail beyond `elapsed`.
        self.isf(s * rng.uniform()).max(elapsed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: f64 = 3600.0;
    /// The z-score of the 90th percentile of the standard normal.
    const Z90: f64 = 1.281_551_565_545;

    fn close(a: f64, b: f64, rel: f64) -> bool {
        (a - b).abs() <= rel * b.abs()
    }

    #[test]
    fn the_numerics_match_known_values() {
        // Γ(5) = 24, Γ(0.5) = √π.
        assert!(close(ln_gamma(5.0), 24f64.ln(), 1e-10));
        assert!(close(
            ln_gamma(0.5),
            std::f64::consts::PI.sqrt().ln(),
            1e-10
        ));
        // I_x(1, 1) = x; I_0.5(a, a) = 0.5.
        assert!(close(inc_beta(1.0, 1.0, 0.3), 0.3, 1e-10));
        assert!(close(inc_beta(3.5, 3.5, 0.5), 0.5, 1e-10));
        // t quantiles: t_1(0.9) = 3.0777, t_2(0.9) = 1.8856, t_10(0.975) = 2.2281.
        assert!(close(t_isf(0.1, 1.0), 3.077_684, 1e-5));
        assert!(close(t_isf(0.1, 2.0), 1.885_618, 1e-5));
        assert!(close(t_isf(0.025, 10.0), 2.228_139, 1e-5));
        assert!(close(t_sf(0.0, 4.0), 0.5, 1e-12));
        assert!(close(t_sf(-1.5, 4.0), 1.0 - t_sf(1.5, 4.0), 1e-12));
    }

    #[test]
    fn the_prior_alone_predicts_its_median_and_p90() {
        let f = Fit::prior(3.0 * H, 6.0 * H, 2.0);
        assert!(close(f.quantile(0.5), 3.0 * H, 0.01), "{}", f.quantile(0.5));
        assert!(close(f.quantile(0.9), 6.0 * H, 0.15), "{}", f.quantile(0.9));
        assert_eq!(f.n, 0);
    }

    #[test]
    fn many_samples_converge_to_the_true_log_normal() {
        // True: median 2h, sigma 0.4 on the log scale. Prior far off.
        let (mu, sigma) = ((2.0 * H).ln(), 0.4);
        let mut rng = Rng::new(7);
        let xs: Vec<f64> = (0..200)
            .map(|_| (mu + sigma * rng.normal()).exp())
            .collect();
        let f = Fit::prior(20.0 * 60.0, H, 2.0).update(&xs);
        assert_eq!(f.n, 200);
        let p90 = (mu + sigma * Z90).exp();
        assert!(close(f.quantile(0.5), 2.0 * H, 0.05), "{}", f.quantile(0.5));
        assert!(
            close(f.quantile(0.9), p90, 0.05),
            "{} vs {p90}",
            f.quantile(0.9)
        );
    }

    #[test]
    fn survival_is_monotone_and_inverts_the_quantile() {
        let f = Fit::prior(H, 3.0 * H, 2.0).update(&[2000.0, 4000.0, 3000.0]);
        assert!(f.survival(0.0) > 0.999_999);
        assert!(f.survival(1.0) > 0.99);
        let mut last = 1.0;
        for i in 1..200 {
            let s = f.survival(f64::from(i) * 300.0);
            assert!(s <= last, "not monotone at {i}");
            last = s;
        }
        for p in [0.01, 0.1, 0.5, 0.9, 0.99, 0.999] {
            let t = f.quantile(p);
            assert!(close(1.0 - f.survival(t), p, 1e-6), "p {p}");
        }
    }

    #[test]
    fn conditional_draws_exceed_the_elapsed_time_and_a_seed_repeats() {
        let f = Fit::prior(H, 2.0 * H, 2.0);
        for elapsed in [600.0, H, 4.0 * H, 40.0 * H] {
            let mut rng = Rng::new(1);
            for _ in 0..500 {
                assert!(f.draw_after(&mut rng, elapsed) >= elapsed);
            }
        }
        let draws = |seed| {
            let mut rng = Rng::new(seed);
            (0..50).map(|_| f.draw(&mut rng)).collect::<Vec<_>>()
        };
        assert_eq!(draws(42), draws(42));
        assert_ne!(draws(42), draws(43));
    }

    #[test]
    fn the_gamma_and_t_draws_have_the_right_mean_and_median() {
        let mut rng = Rng::new(3);
        let n = 20_000;
        let g: f64 = (0..n).map(|_| rng.gamma(2.5)).sum::<f64>() / f64::from(n);
        assert!(close(g, 2.5, 0.03), "{g}");
        let g: f64 = (0..n).map(|_| rng.gamma(0.5)).sum::<f64>() / f64::from(n);
        assert!(close(g, 0.5, 0.05), "{g}");
        let above = (0..n).filter(|_| rng.student_t(3.0) > 0.0).count();
        assert!((9_500..10_500).contains(&above), "{above}");
    }
}
