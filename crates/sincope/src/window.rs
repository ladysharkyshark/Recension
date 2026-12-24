//! How the filter fades out.
//!
//! The ideal filter is infinitely long, so it has to be cut off somewhere.
//! Cutting it abruptly lets unwanted frequencies leak through. A window is the
//! curve that fades it out instead: 1 in the centre, close to 0 at the ends.
//!
//! <div>
#![doc = include_str!("../docs/figures/windows.svg")]
//! </div>
//!
//! A window that fades more gently blocks unwanted frequencies better, but
//! separates neighbouring frequencies less sharply.
//!
//! Further reading:
//! - [Window function](https://en.wikipedia.org/wiki/Window_function) on
//!   Wikipedia compares all of these and many more
//! - [Kaiser window](https://ccrma.stanford.edu/~jos/sasp/Kaiser_Window.html),
//!   from Julius O. Smith's *Spectral Audio Signal Processing*

use crate::math::{bessel_i0_sqrt, cos_pi};

/// A window function.
///
/// This is an enum rather than a trait because trait methods can't be called at
/// compile time on stable Rust.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum Window {
    /// No fading at all. Useful for comparison, rarely for audio.
    Rectangular,

    /// One raised cosine: `½ + ½·cos(πt)`.
    ///
    /// Leakage starts at about -31 dB and falls off quickly.
    Hann,

    /// Four cosines, chosen by Harris to keep all leakage below -92 dB.
    BlackmanHarris,

    /// The Kaiser window: close to the best possible trade-off, with a knob.
    ///
    /// `w(t) = I₀(β·√(1 - t²)) / I₀(β)`
    ///
    /// Use [`Window::kaiser`] to choose `beta` from a target in decibels.
    Kaiser {
        /// The shape. 0 is rectangular, and larger values fade more gently.
        beta: f64,
    },
}

impl Window {
    /// The Kaiser window whose leakage is about `attenuation` dB down.
    ///
    /// Uses Kaiser's own formula, `β = 0.1102·(A - 8.7)`, like
    /// [`kaiser_beta`](https://docs.scipy.org/doc/scipy/reference/generated/scipy.signal.kaiser_beta.html)
    /// in SciPy.
    ///
    /// # Panics
    ///
    /// If `attenuation` is not above 50 dB, where a different formula applies. In
    /// a `const`, that is a compile error.
    #[must_use]
    pub const fn kaiser(attenuation: f64) -> Self {
        assert!(attenuation > 50.0, "attenuation must be above 50 dB");
        Self::Kaiser {
            beta: 0.1102 * (attenuation - 8.7),
        }
    }

    /// The weight at `t`, where 0 is the centre and ±1 are the ends.
    ///
    /// Always 0 outside of that range.
    #[must_use]
    pub const fn weight(self, t: f64) -> f64 {
        self.unscaled(t) / self.unscaled(0.0)
    }

    /// [`weight`](Self::weight) times some constant.
    ///
    /// For Kaiser, the constant takes as long to compute as the weight itself.
    /// Tables divide by the sum of their weights anyway, so they don't need it.
    pub(crate) const fn unscaled(self, t: f64) -> f64 {
        if t.abs() > 1.0 {
            return 0.0;
        }

        match self {
            Self::Rectangular => 1.0,
            Self::Hann => 0.5 + 0.5 * cos_pi(t),
            Self::BlackmanHarris => {
                0.35875
                    + 0.48829 * cos_pi(t)
                    + 0.14128 * cos_pi(2.0 * t)
                    + 0.01168 * cos_pi(3.0 * t)
            }
            Self::Kaiser { beta } => bessel_i0_sqrt(beta * beta * (1.0 - t * t)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Window; 5] = [
        Window::Rectangular,
        Window::Hann,
        Window::BlackmanHarris,
        Window::kaiser(60.0),
        Window::kaiser(125.0),
    ];

    #[test]
    fn is_one_in_the_centre() {
        for window in ALL {
            assert!((window.weight(0.0) - 1.0).abs() < 1e-12, "{window:?}");
        }
    }

    #[test]
    fn is_symmetric() {
        for window in ALL {
            for i in 0..=1000 {
                let t = f64::from(i) / 1000.0;
                let difference = window.weight(t) - window.weight(-t);
                assert!(difference.abs() < 1e-15, "{window:?} at {t}");
            }
        }
    }

    #[test]
    fn is_zero_outside() {
        for window in ALL {
            assert_eq!(window.weight(1.0001), 0.0);
            assert_eq!(window.weight(-7.0), 0.0);
        }
    }

    /// The interpolator this crate grew out of multiplied by π twice, so its
    /// window rose and fell about three times. This is the test for that.
    #[test]
    fn only_ever_fades_from_the_centre_out() {
        for window in ALL {
            let mut previous = window.weight(0.0);
            for i in 1..=1000 {
                let weight = window.weight(f64::from(i) / 1000.0);
                assert!(weight <= previous + 1e-15, "{window:?} rises at step {i}");
                previous = weight;
            }
        }
    }

    #[test]
    fn has_nearly_faded_out_at_the_ends() {
        assert!(Window::Hann.weight(1.0).abs() < 1e-15);
        assert!((Window::BlackmanHarris.weight(1.0) - 0.000_06).abs() < 1e-15);
        assert!(Window::kaiser(125.0).weight(1.0) < 0.000_03);
    }
}
