//! The few functions filter design needs, as `const fn`.
//!
//! The standard library has better versions of these, but they can't run at
//! compile time and don't exist in `no_std`. These only have to be accurate:
//! they build tables once and never touch audio.

use core::f64::consts::PI;

/// `sin(πx)`.
///
/// Taking `x` in half turns makes the reduction exact: subtracting a whole
/// number loses nothing, while subtracting a multiple of π would.
///
/// `x` must be smaller than 2⁵³ in magnitude.
pub(crate) const fn sin_pi(x: f64) -> f64 {
    // The nearest whole number of half turns. `as` truncates towards zero.
    let nearest = (if x < 0.0 { x - 0.5 } else { x + 0.5 }) as i64;
    let angle = PI * (x - nearest as f64); // now within ±π/2

    // Taylor series: x - x³/3! + x⁵/5! - ...
    // The first term left out is below 1e-18 for |angle| ≤ π/2.
    let square = angle * angle;
    let (mut sum, mut term, mut n) = (angle, angle, 1);
    while n <= 11 {
        term *= -square / ((2 * n * (2 * n + 1)) as f64);
        sum += term;
        n += 1;
    }

    // Every half turn flips the sign.
    if nearest % 2 == 0 { sum } else { -sum }
}

/// `cos(πx)`. See [`sin_pi`].
pub(crate) const fn cos_pi(x: f64) -> f64 {
    sin_pi(x + 0.5)
}

/// `sin(πx) / (πx)`, and 1 at `x = 0`.
pub(crate) const fn sinc(x: f64) -> f64 {
    if x == 0.0 { 1.0 } else { sin_pi(x) / (PI * x) }
}

/// `I₀(√y)`: the zeroth-order modified Bessel function of the first kind.
///
/// It takes the square of the usual argument, because the series only contains
/// even powers and the Kaiser window would otherwise need a square root that
/// isn't available in `const fn`:
///
/// `I₀(√y) = Σ (y/4)ᵏ / (k!)²`
pub(crate) const fn bessel_i0_sqrt(y: f64) -> f64 {
    let quarter = y / 4.0;
    let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
    // Every term is positive, so nothing cancels and we can stop as soon as
    // the terms stop mattering.
    while term > 1e-17 * sum {
        term *= quarter / (k * k);
        sum += term;
        k += 1.0;
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only within one turn. Beyond that, rounding `PI * x` makes the standard
    /// library's answer the less accurate of the two.
    #[test]
    fn sines_match_the_standard_library() {
        for i in -10_000..=10_000 {
            let x = f64::from(i) / 10_000.0;
            assert!((sin_pi(x) - (PI * x).sin()).abs() < 1e-15, "sin_pi({x})");
            assert!((cos_pi(x) - (PI * x).cos()).abs() < 1e-15, "cos_pi({x})");
        }
    }

    #[test]
    fn sines_repeat_every_two_half_turns() {
        // Multiples of 1/1024 survive the additions exactly.
        for i in -1024..=1024 {
            let x = f64::from(i) / 1024.0;
            for turns in [2.0, -2.0, 200.0, -65_536.0] {
                assert_eq!(sin_pi(x + turns), sin_pi(x), "sin_pi({x} + {turns})");
            }
        }
    }

    #[test]
    fn sine_is_exact_where_it_should_be() {
        for i in -1000_i32..=1000 {
            assert_eq!(sin_pi(f64::from(i)), 0.0);
            let peak = if i % 2 == 0 { 1.0 } else { -1.0 };
            assert!((sin_pi(f64::from(i) + 0.5) - peak).abs() < 1e-15);
        }
    }

    #[test]
    fn sinc_is_one_at_zero_and_zero_at_whole_numbers() {
        assert_eq!(sinc(0.0), 1.0);
        assert!((sinc(1e-9) - 1.0).abs() < 1e-15);
        for i in 1..100 {
            assert_eq!(sinc(f64::from(i)), 0.0);
            assert_eq!(sinc(f64::from(-i)), 0.0);
        }
    }

    /// The expected values come from a different definition, the integral
    /// `I₀(x) = 1/π · ∫ exp(x·cos θ) dθ` from 0 to π.
    #[test]
    fn bessel_matches_its_integral() {
        for (x, expected) in [
            (0.0, 1.0),
            (1.0, 1.266_065_877_752_008_4),
            (2.0, 2.279_585_302_336_067_3),
            (5.0, 27.239_871_823_604_446),
            (10.0, 2_815.716_628_466_254_4),
        ] {
            let actual = bessel_i0_sqrt(x * x);
            assert!(
                (actual / expected - 1.0).abs() < 1e-14,
                "I0({x}) = {actual}"
            );
        }
    }
}
