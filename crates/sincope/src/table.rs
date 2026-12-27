//! The numbers to multiply samples with.
//!
//! The curve of a [`WindowedSinc`] is smooth, but input samples sit at whole
//! positions. So for one output sample, only the heights of the curve above
//! those positions matter. A [`Table`] works them out in advance.
//!
//! <div>
#![doc = include_str!("../docs/figures/rows.svg")]
//! </div>
//!
//! How many different rows are needed? From 44.1 to 48 kHz, every 147 input
//! samples become 160 output samples, and then the pattern starts over. Outputs
//! therefore land on exactly 160 different spots between two input samples, and
//! 160 rows cover them all without rounding.
//!
//! Splitting a filter into rows like this is called a
//! [polyphase filter](https://ccrma.stanford.edu/~jos/sasp/Polyphase_Decomposition.html).
//!
//! Two kinds of filters have something better: a [`HalfBand`] skips the weights
//! that are zero, and a [`Spectrum`] is for very long ones.

use crate::{fft, filter::WindowedSinc};

/// One row of weights for each of `ROWS` positions between two input samples.
///
/// `TAPS` is the length of a row: how many input samples make up one output
/// sample. "Tap" is the usual word for one weight of a filter.
///
/// ```
/// use sincope::{filter::{Response, WindowedSinc}, table::Table};
///
/// const FILTER: WindowedSinc = Response {
///     passband: 20_000.0,
///     stopband: 24_100.0,
///     attenuation: 125.0,
/// }
/// .design(44_100.0);
///
/// // Built while compiling, and stored in the program.
/// static TABLE: Table<160, { FILTER.taps() }> = Table::new(&FILTER);
///
/// assert_eq!(TABLE.row(0).len(), 92);
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct Table<const ROWS: usize, const TAPS: usize> {
    rows: [[f32; TAPS]; ROWS],
}

impl<const ROWS: usize, const TAPS: usize> Table<ROWS, TAPS> {
    /// How many taps come before the input sample that the output is at or just
    /// after. That one and the rest follow it.
    pub(crate) const BEFORE: usize = TAPS / 2 - 1;

    /// Work out all rows for a filter.
    ///
    /// # Panics
    ///
    /// If `TAPS` is odd or shorter than [`WindowedSinc::taps`], or if `ROWS` is
    /// 0. In a `const` or `static`, that is a compile error.
    #[must_use]
    pub const fn new(filter: &WindowedSinc) -> Self {
        assert!(ROWS > 0, "a table needs at least one row");
        assert!(TAPS.is_multiple_of(2), "TAPS must be even");
        assert!(TAPS >= filter.taps(), "TAPS is too short for this filter");

        let mut rows = [[0.0; TAPS]; ROWS];
        let mut row = 0;
        while row <= ROWS / 2 {
            rows[row] = Self::build_row(filter, row as f64 / ROWS as f64);
            row += 1;
        }
        // Being a quarter of the way there from the left is the same as three
        // quarters from the right. So the other half of the rows are mirrored,
        // which halves the compile time.
        while row < ROWS {
            let mut tap = 0;
            while tap < TAPS {
                rows[row][tap] = rows[ROWS - row][TAPS - 1 - tap];
                tap += 1;
            }
            row += 1;
        }
        Self { rows }
    }

    /// The weights for an output `fraction` of the way to the next input sample.
    const fn build_row(filter: &WindowedSinc, fraction: f64) -> [f32; TAPS] {
        let mut exact = [0.0; TAPS];
        let mut sum = 0.0;
        let mut tap = 0;
        while tap < TAPS {
            // How far this input sample is from the output.
            let distance = tap as f64 - Self::BEFORE as f64 - fraction;
            exact[tap] = filter.unscaled_at(distance);
            sum += exact[tap];
            tap += 1;
        }

        // The weights should add up to 1, or the volume would change slightly
        // from one row to the next. They nearly do. Dividing makes it exact.
        let mut rounded = [0.0; TAPS];
        let mut tap = 0;
        while tap < TAPS {
            rounded[tap] = (exact[tap] / sum) as f32;
            tap += 1;
        }
        rounded
    }

    /// The weights for an output `index / ROWS` of the way from one input sample
    /// to the next.
    ///
    /// # Panics
    ///
    /// If `index` is not below `ROWS`.
    #[must_use]
    pub const fn row(&self, index: usize) -> &[f32; TAPS] {
        &self.rows[index]
    }
}

/// The weights of a filter that halves the sample rate.
///
/// When the cutoff is at exactly a quarter of the input's sample rate, the curve
/// is zero at every second sample. Those can be skipped. The rest come in pairs
/// that are equally far from the centre and have the same weight.
///
/// <div>
#[doc = include_str!("../docs/figures/half-band.svg")]
/// </div>
///
/// From 96 to 48 kHz, that leaves 27 multiplications per output instead of 102.
/// This is known as a [half-band filter](https://en.wikipedia.org/wiki/Half-band_filter).
#[derive(Clone, Debug, PartialEq)]
pub struct HalfBand<const PAIRS: usize> {
    /// Almost exactly one half.
    pub(crate) centre: f32,
    /// From the centre out.
    pub(crate) weights: [f32; PAIRS],
}

impl<const PAIRS: usize> HalfBand<PAIRS> {
    /// Work out the weights.
    ///
    /// # Panics
    ///
    /// If the cutoff isn't at a quarter of the sample rate, or if `PAIRS` is less
    /// than [`WindowedSinc::pairs`]. In a `const` or `static`, that is a compile
    /// error.
    #[must_use]
    pub const fn new(filter: &WindowedSinc) -> Self {
        assert!(
            filter.bandwidth == 0.5,
            "halving needs a passband and stopband that add up to half the sample rate. \
             In `convert!`, use `Folding::AbovePassband` as in `LowLatency`, or leave out `halve`"
        );
        assert!(
            PAIRS >= filter.pairs(),
            "PAIRS is too short for this filter"
        );

        let mut exact = [0.0; PAIRS];
        let mut sum = filter.unscaled_at(0.0);
        let mut pair = 0;
        while pair < PAIRS {
            exact[pair] = filter.unscaled_at((2 * pair + 1) as f64);
            sum += 2.0 * exact[pair];
            pair += 1;
        }

        // Make everything add up to 1, by changing all weights by the same factor.
        // Setting the centre to exactly one half instead would let more through
        // at the edge of the stopband (1.3 dB more, from 96 to 48 kHz).
        let mut weights = [0.0; PAIRS];
        let mut pair = 0;
        while pair < PAIRS {
            weights[pair] = (exact[pair] / sum) as f32;
            pair += 1;
        }
        Self {
            centre: (filter.unscaled_at(0.0) / sum) as f32,
            weights,
        }
    }
}

/// A long filter as a spectrum, for [`Spectral`](crate::stage::Spectral).
///
/// Applying it takes one multiplication per frequency, however long the filter
/// is.
#[derive(Clone, Debug, PartialEq)]
pub struct Spectrum<const UP: usize, const DOWN: usize> {
    /// How much to multiply each frequency with, in the order of
    /// [`fft::position`].
    pub(crate) gains: [f32; fft::LONGEST],
    /// Samples at each end of a block of input that only help to compute the
    /// others.
    pub(crate) overlap: usize,
}

impl<const UP: usize, const DOWN: usize> Spectrum<UP, DOWN> {
    /// Samples in a block of input and in a block of output.
    pub(crate) const INPUT: usize = Self::BLOCK * DOWN;
    pub(crate) const OUTPUT: usize = Self::BLOCK * UP;

    /// The largest power of two that keeps both short enough.
    const BLOCK: usize = {
        let longest = fft::LONGEST / if UP > DOWN { UP } else { DOWN };
        assert!(
            longest >= 16,
            "the ratio is too complicated for an FFT. In `convert!`, leave out `sharp`"
        );
        1 << longest.ilog2()
    };

    pub(crate) const FORWARD: &'static fft::Plan = &fft::Plan::new(Self::INPUT);
    pub(crate) const INVERSE: &'static fft::Plan = &fft::Plan::new(Self::OUTPUT);

    /// Work out the spectrum.
    ///
    /// The filter has to be designed for the rate of the input.
    ///
    /// # Panics
    ///
    /// In a `const` or `static`, these are compile errors:
    ///
    /// - The filter lets something through that the lower of the two rates can't
    ///   hold.
    /// - The filter is longer than half a block.
    /// - `UP` or `DOWN` is more than 160, or has a prime factor above 7.
    #[must_use]
    pub const fn new(filter: &WindowedSinc) -> Self {
        // A whole number of samples in both rates.
        let overlap = filter.reach().next_multiple_of(DOWN);
        assert!(
            4 * overlap <= Self::INPUT,
            "the filter is too long. Use a lower attenuation or a wider transition"
        );

        let mut half = [0.0; fft::LONGEST];
        let mut i = 0;
        while i <= filter.reach() {
            half[i] = filter.unscaled_at(i as f64);
            i += 1;
        }
        let (half, _) = half.split_at(filter.reach() + 1);
        let spectrum = fft::symmetric_spectrum(half, Self::INPUT);

        let nyquist = if UP < DOWN { Self::OUTPUT } else { Self::INPUT } / 2;
        assert!(
            spectrum[nyquist].abs() < 1e-5 * spectrum[0],
            "an FFT needs `Folding::Nowhere`, as in `Full`"
        );

        // The gain at 0 Hz should be 1. The transforms multiply by the number of
        // input samples, so this takes that out as well.
        let scale = 1.0 / (spectrum[0] * Self::INPUT as f64);
        let mut gains = [0.0; fft::LONGEST];
        let mut i = 0;
        while i < Self::INPUT {
            gains[fft::position(i)] = (spectrum[i] * scale) as f32;
            i += 1;
        }
        Self { gains, overlap }
    }

    /// New input samples in each block.
    pub(crate) const fn step(&self) -> usize {
        Self::INPUT - 2 * self.overlap
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter::Response;

    const FILTER: WindowedSinc = Response {
        passband: 20_000.0,
        stopband: 24_100.0,
        attenuation: 125.0,
    }
    .design(44_100.0);
    const TAPS: usize = FILTER.taps();
    static TABLE: Table<160, TAPS> = Table::new(&FILTER);

    #[test]
    fn rows_add_up_to_one() {
        for index in 0..160 {
            let sum: f64 = TABLE.row(index).iter().copied().map(f64::from).sum();
            assert!((sum - 1.0).abs() < 1e-7, "row {index} adds up to {sum}");
        }
    }

    /// Half of the rows are copied from the other half, so compare with the curve.
    #[test]
    fn every_row_follows_the_curve() {
        for index in 0..160 {
            for (tap, &weight) in TABLE.row(index).iter().enumerate() {
                let before = Table::<160, TAPS>::BEFORE as f64;
                let distance = tap as f64 - before - index as f64 / 160.0;
                assert!((f64::from(weight) - FILTER.at(distance)).abs() < 2e-7);
            }
        }
    }

    /// Being a quarter of the way there from the left looks the same as being
    /// three quarters of the way there from the right.
    #[test]
    fn rows_mirror_each_other() {
        for index in 1..160 {
            let mirrored = TABLE.row(160 - index).iter().rev();
            for (a, b) in TABLE.row(index).iter().zip(mirrored) {
                assert!((a - b).abs() < 1e-7, "row {index}");
            }
        }
    }

    #[test]
    fn the_first_row_is_centred_on_an_input_sample() {
        let row = TABLE.row(0);
        let largest = (0..TAPS).max_by(|&a, &b| row[a].total_cmp(&row[b]));
        assert_eq!(largest, Some(Table::<160, TAPS>::BEFORE));
    }

    #[test]
    fn extra_taps_are_zero() {
        let longer = Table::<4, { TAPS + 8 }>::new(&FILTER);
        for index in 0..4 {
            assert_eq!(longer.row(index)[..4], [0.0; 4]);
            assert_eq!(longer.row(index)[TAPS + 5..], [0.0; 3]);
        }
    }

    #[test]
    #[should_panic(expected = "too short")]
    fn rejects_a_table_that_would_cut_the_filter_off() {
        let _ = Table::<1, { TAPS - 2 }>::new(&FILTER);
    }

    const HALF: WindowedSinc = Response {
        passband: 20_000.0,
        stopband: 28_000.0,
        attenuation: 125.0,
    }
    .design(96_000.0);

    /// Skipping every second sample is only allowed because of this.
    #[test]
    fn a_half_band_filter_is_zero_at_even_distances() {
        for distance in (2..=HALF.reach()).step_by(2) {
            assert!(HALF.at(distance as f64).abs() < 1e-16, "{distance}");
        }
    }

    #[test]
    fn a_half_band_filter_has_the_same_weights_as_a_table() {
        const PAIRS: usize = HALF.pairs();
        static FULL: Table<1, { HALF.taps() }> = Table::new(&HALF);
        static SPLIT: HalfBand<PAIRS> = HalfBand::new(&HALF);
        let centre = Table::<1, { HALF.taps() }>::BEFORE;
        assert!((SPLIT.centre - FULL.row(0)[centre]).abs() < 1e-7);
        for (pair, weight) in SPLIT.weights.iter().enumerate() {
            if let Some(expected) = FULL.row(0).get(centre + 2 * pair + 1) {
                assert!((weight - expected).abs() < 1e-7, "pair {pair}");
            }
        }
    }
}
