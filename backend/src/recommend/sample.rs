//! 推荐用到的两种随机数。自己写是为了不为它们多带一个依赖。

use rand::Rng;

/// 标准正态分布（Box–Muller）。
pub fn normal(rng: &mut impl Rng) -> f32 {
    let u: f32 = rng.random::<f32>().max(f32::MIN_POSITIVE);
    let v: f32 = rng.random();
    (-2.0 * u.ln()).sqrt() * (std::f32::consts::TAU * v).cos()
}

/// Gamma(shape, 1)，要求 shape ≥ 1（Marsaglia–Tsang）。
fn gamma(rng: &mut impl Rng, shape: f32) -> f32 {
    let d = shape.max(1.0) - 1.0 / 3.0;
    let c = 1.0 / (9.0 * d).sqrt();
    loop {
        let x = normal(rng);
        let v = 1.0 + c * x;
        if v <= 0.0 {
            continue;
        }
        let v = v * v * v;
        let u: f32 = rng.random::<f32>().max(f32::MIN_POSITIVE);
        if u.ln() < 0.5 * x * x + d - d * v + d * v.ln() {
            return d * v;
        }
    }
}

/// Beta(a, b)，要求 a、b ≥ 1。
pub fn beta(rng: &mut impl Rng, a: f32, b: f32) -> f32 {
    let x = gamma(rng, a);
    let y = gamma(rng, b);
    if x + y <= 0.0 {
        0.5
    } else {
        x / (x + y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{rngs::StdRng, SeedableRng};

    #[test]
    fn beta_has_the_right_mean_and_stays_in_range() {
        let mut rng = StdRng::seed_from_u64(7);
        for (a, b) in [(1.0, 1.0), (3.0, 1.0), (1.0, 8.0), (20.0, 5.0)] {
            let samples: Vec<f32> = (0..20_000).map(|_| beta(&mut rng, a, b)).collect();
            assert!(samples.iter().all(|x| (0.0..=1.0).contains(x)));
            let mean = samples.iter().sum::<f32>() / samples.len() as f32;
            assert!(
                (mean - a / (a + b)).abs() < 0.01,
                "Beta({a},{b}) 均值 {mean}"
            );
        }
    }

    #[test]
    fn normal_is_centered_with_unit_spread() {
        let mut rng = StdRng::seed_from_u64(11);
        let samples: Vec<f32> = (0..50_000).map(|_| normal(&mut rng)).collect();
        let mean = samples.iter().sum::<f32>() / samples.len() as f32;
        let variance =
            samples.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / samples.len() as f32;
        assert!(mean.abs() < 0.02, "均值 {mean}");
        assert!((variance - 1.0).abs() < 0.03, "方差 {variance}");
    }
}
