//! Which frequencies stay, and which go.
//!
//! Changing the sample rate can create frequencies that weren't in the music.
//! A low-pass filter prevents that, by keeping everything below one frequency
//! and removing everything above another.
//!
//! There are two types here, for the two ways to think about it:
//! - [`Response`] says what you want: "keep up to 20 kHz, 125 dB less from
//!   24.1 kHz".
//! - [`WindowedSinc`] is a filter that does it: a curve to multiply samples with.
//!
//! [`Response::design`] turns the first into the second.
//!
//! <div>
#![doc = include_str!("../docs/figures/response.svg")]
//! </div>
//!
//! Further reading:
//! - [Windowed-sinc filters](https://dspguide.com/ch16/2.htm), from *The
//!   Scientist and Engineer's Guide to Digital Signal Processing*
//! - [Theory of ideal bandlimited interpolation](https://ccrma.stanford.edu/~jos/resample/Theory_Ideal_Bandlimited_Interpolation.html),
//!   by Julius O. Smith

use crate::{math::sinc, window::Window};
use core::f64::consts::PI;

/// What a low-pass filter should do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Response {
    /// Frequencies up to this one, in Hz, are kept as they are.
    pub passband: f64,
    /// Frequencies from this one up, in Hz, are removed.
    ///
    /// The closer this is to [`passband`](Self::passband), the longer the
    /// filter and the slower the conversion.
    pub stopband: f64,
    /// How much quieter removed frequencies become, in dB.
    ///
    /// For reference, the noise in 16-bit audio is around 96 dB down.
    pub attenuation: f64,
}

impl Response {
    /// Attenuation to aim for, in dB, so that the result is at least what was
    /// asked for.
    ///
    /// Kaiser's formulas are estimates. Measured on finished filters, they fall
    /// short by under 1 dB up to 110 dB, and by about 6 dB at 160 dB. This stays
    /// just above that, and `tests/response.rs` checks it.
    const fn target(self) -> f64 {
        self.attenuation + 1.5 + 0.12 * (self.attenuation - 110.0).max(0.0)
    }

    /// Design a filter for audio at `sample_rate` Hz.
    ///
    /// The cutoff goes halfway between the passband and the stopband. The length
    /// comes from Kaiser's estimate, `N - 1 = (A - 7.95) / (2.285·Δω)`, where
    /// `Δω` is the width of the transition in radians per sample.
    ///
    /// It aims slightly higher than `attenuation`, because the estimate tends to
    /// fall short. You get at least what you asked for.
    ///
    /// # Panics
    ///
    /// If the bands are out of order or above the sample rate, or if
    /// `attenuation` is not between 50 and 160 dB. In a `const`, that is a compile
    /// error.
    #[must_use]
    pub const fn design(self, sample_rate: f64) -> WindowedSinc {
        assert!(self.passband >= 0.0, "passband must not be negative");
        assert!(
            self.stopband > self.passband,
            "stopband must be above passband"
        );
        assert!(
            self.stopband < sample_rate,
            "stopband must be below the sample rate"
        );

        assert!(
            self.attenuation > 50.0 && self.attenuation <= 160.0,
            "attenuation must be above 50 dB and at most 160 dB"
        );

        let transition = 2.0 * PI * (self.stopband - self.passband) / sample_rate;
        let mut attenuation = self.target();
        let mut half_width = kaiser_half_width(attenuation, transition);
        // The estimate gets worse for short filters. Tested on about 800 of them,
        // this is enough.
        if half_width < 40.0 {
            attenuation += 3.0;
            half_width = kaiser_half_width(attenuation, transition);
        }

        WindowedSinc {
            // Halfway is (passband + stopband) / 2, and Nyquist is half the rate.
            bandwidth: (self.passband + self.stopband) / sample_rate,
            // Ending exactly on a sample makes the result several dB better.
            half_width: round_up(half_width) as f64,
            window: Window::kaiser(attenuation),
        }
    }
}

/// Kaiser's estimate, for one side of the filter.
const fn kaiser_half_width(attenuation: f64, transition: f64) -> f64 {
    (attenuation - 7.95) / (2.285 * transition) / 2.0
}

/// `f64::ceil`, but `const`.
const fn round_up(x: f64) -> usize {
    let whole = x as usize;
    if whole as f64 == x { whole } else { whole + 1 }
}

/// A low-pass filter: the ideal `sinc` curve, faded out by a [`Window`].
///
/// <div>
#[doc = include_str!("../docs/figures/windowed-sinc.svg")]
/// </div>
///
/// To compute an output sample, lay this curve over the input with its centre
/// at the output's position. Multiply each input sample by the height of the
/// curve above it, and add everything up.
///
/// Fill in the fields yourself for full control, or let [`Response::design`]
/// choose them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowedSinc {
    /// How much of the band to keep, from 0 to 1, where 1 is everything the
    /// sample rate can hold.
    pub bandwidth: f64,
    /// The distance from the centre to each end, in input samples.
    pub half_width: f64,
    /// How the curve fades out.
    pub window: Window,
}

impl WindowedSinc {
    /// The height of the curve, `t` input samples away from its centre.
    #[must_use]
    pub const fn at(&self, t: f64) -> f64 {
        self.bandwidth * sinc(self.bandwidth * t) * self.window.weight(t / self.half_width)
    }

    /// [`at`](Self::at) times some constant, for tables.
    pub(crate) const fn unscaled_at(&self, t: f64) -> f64 {
        sinc(self.bandwidth * t) * self.window.unscaled(t / self.half_width)
    }

    /// The whole number of input samples needed to each side of the centre.
    #[must_use]
    pub const fn reach(&self) -> usize {
        round_up(self.half_width)
    }

    /// The number of input samples needed for each output sample.
    #[must_use]
    pub const fn taps(&self) -> usize {
        2 * self.reach()
    }

    /// The number of sample pairs needed to halve the sample rate, for
    /// [`HalfBand`](crate::table::HalfBand).
    #[must_use]
    pub const fn pairs(&self) -> usize {
        self.reach().div_ceil(2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILTER: WindowedSinc = Response {
        passband: 20_000.0,
        stopband: 24_100.0,
        attenuation: 125.0,
    }
    .design(44_100.0);

    #[test]
    fn peak_is_the_bandwidth() {
        assert!((FILTER.at(0.0) - FILTER.bandwidth).abs() < 1e-12);
    }

    #[test]
    fn is_symmetric() {
        for i in 0..1000 {
            let t = f64::from(i) * 0.05;
            assert!((FILTER.at(t) - FILTER.at(-t)).abs() < 1e-15);
        }
    }

    #[test]
    fn is_zero_beyond_its_reach() {
        let reach = FILTER.reach() as f64;
        assert!((FILTER.half_width..FILTER.half_width + 1.0).contains(&reach));
        assert_eq!(FILTER.at(reach + 0.001), 0.0);
        assert_eq!(FILTER.at(-reach - 0.001), 0.0);
    }

    #[test]
    fn reach_keeps_whole_numbers() {
        let filter = WindowedSinc {
            half_width: 64.0,
            ..FILTER
        };
        assert_eq!(filter.reach(), 64);
    }

    #[test]
    fn a_narrower_transition_needs_a_longer_filter() {
        let strict = Response {
            passband: 20_000.0,
            stopband: 22_050.0,
            attenuation: 125.0,
        }
        .design(44_100.0);
        // Half the room needs twice the length, apart from rounding.
        assert!((strict.half_width / FILTER.half_width - 2.0).abs() < 0.05);
    }

    #[test]
    #[should_panic(expected = "stopband must be above passband")]
    fn rejects_bands_in_the_wrong_order() {
        let _ = Response {
            passband: 20_000.0,
            stopband: 19_000.0,
            attenuation: 125.0,
        }
        .design(44_100.0);
    }
}
