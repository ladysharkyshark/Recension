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

use crate::filter::WindowedSinc;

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
        while row < ROWS {
            rows[row] = Self::build_row(filter, row as f64 / ROWS as f64);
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
            exact[tap] = filter.at(distance);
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
}
