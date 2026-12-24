//! The inner loops, where nearly all the time goes.
//!
//! They are plain loops over arrays, written so that LLVM can turn them into
//! SIMD instructions. Two things make that possible:
//!
//! - **Algebraic operations.** Adding floats in a different order gives a
//!   slightly different result, so normally the compiler isn't allowed to. With
//!   [`f32::algebraic_add`] it is, and it can add many at once.
//! - **Several outputs at a time.** Neighbouring calculations share work, such
//!   as loading the same weights.
//!
//! # Newer CPUs
//!
//! A program built for any x86-64 CPU can't use AVX2, which handles twice as
//! many samples per instruction and has been around since 2013. So the same
//! loops are compiled a second time with AVX2 switched on, and [`for_this_cpu`]
//! picks one while running.

// The only `unsafe` in the crate is in `for_this_cpu`.
#![allow(unsafe_code)]

use crate::{
    fft::{self, Buffer},
    table::{HalfBand, Spectrum, Table},
};

/// Outputs that are computed together by [`block`].
pub(crate) const LANES: usize = 8;

/// Outputs that are computed together by [`halve`].
///
/// LLVM is picky about this number. In measurements, 32 was several times
/// slower than 64.
pub(crate) const HALVE_LANES: usize = 64;

/// Defines a function that runs `$generic`, compiled for AVX2 if the CPU has it.
macro_rules! for_this_cpu {
    (
        $(#[$meta:meta])*
        fn $name:ident<$(const $param:ident),*>($($arg:ident: $type:ty),* $(,)?) = $generic:ident;
    ) => {
        $(#[$meta])*
        #[inline]
        pub(crate) fn $name<$(const $param: usize),*>($($arg: $type),*) {
            #[cfg(all(feature = "std", target_arch = "x86_64", not(target_feature = "avx2")))]
            {
                #[target_feature(enable = "avx2,fma")]
                fn avx2<$(const $param: usize),*>($($arg: $type),*) {
                    $generic::<$($param),*>($($arg),*);
                }

                if std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma") {
                    // SAFETY: the CPU has the features this was compiled for.
                    return unsafe { avx2::<$($param),*>($($arg),*) };
                }
            }

            $generic::<$($param),*>($($arg),*);
        }
    };
}

for_this_cpu! {
    /// Compute any number of outputs, starting at `row`, one at a time.
    ///
    /// `input` is as in [`block`].
    fn singles<const UP, const DOWN, const TAPS>(
        table: &Table<UP, TAPS>,
        row: usize,
        input: &[f32],
        output: &mut [f32],
    ) = singles_generic;
}

#[inline(always)]
fn singles_generic<const UP: usize, const DOWN: usize, const TAPS: usize>(
    table: &Table<UP, TAPS>,
    mut row: usize,
    input: &[f32],
    output: &mut [f32],
) {
    let mut start = 0;
    for output in output {
        let samples = input[start..].first_chunk().expect("the caller checks");
        *output = dot(samples, table.row(row));

        row += DOWN;
        start += row / UP;
        row %= UP;
    }
}

/// Multiply each sample with its weight and add everything up.
#[inline(always)]
fn dot<const TAPS: usize>(samples: &[f32; TAPS], weights: &[f32; TAPS]) -> f32 {
    let mut sum = 0.0_f32;
    for i in 0..TAPS {
        sum = sum.algebraic_add(samples[i].algebraic_mul(weights[i]));
    }
    sum
}

for_this_cpu! {
    /// Compute `LANES * UP` outputs, starting at `row`.
    ///
    /// Outputs that are `UP` apart use the same row, with samples that are
    /// exactly `DOWN` apart. Computing them together means loading each weight
    /// once instead of eight times.
    ///
    /// `input` starts with the first sample of the first output, and has to
    /// contain all samples of the last one.
    fn block<const UP, const DOWN, const TAPS>(
        table: &Table<UP, TAPS>,
        row: usize,
        input: &[f32],
        output: &mut [f32],
    ) = block_generic;
}

#[inline(always)]
fn block_generic<const UP: usize, const DOWN: usize, const TAPS: usize>(
    table: &Table<UP, TAPS>,
    mut row: usize,
    input: &[f32],
    output: &mut [f32],
) {
    let output = &mut output[..LANES * UP];
    let mut start = 0;
    for i in 0..UP {
        let weights = table.row(row);
        let samples: [&[f32]; LANES] =
            core::array::from_fn(|lane| &input[start + lane * DOWN..][..TAPS]);

        let mut sums = [0.0_f32; LANES];
        for tap in 0..TAPS {
            for lane in 0..LANES {
                sums[lane] =
                    sums[lane].algebraic_add(samples[lane][tap].algebraic_mul(weights[tap]));
            }
        }
        for lane in 0..LANES {
            output[i + lane * UP] = sums[lane];
        }

        row += DOWN;
        start += row / UP;
        row %= UP;
    }
}

for_this_cpu! {
    /// Compute [`HALVE_LANES`] neighbouring outputs of a half-band filter.
    ///
    /// `even` has the sample at each output. `odd` has the samples in between,
    /// starting `PAIRS` before the first output.
    fn halve<const PAIRS>(
        filter: &HalfBand<PAIRS>,
        even: &[f32; HALVE_LANES],
        odd: &[f32],
        output: &mut [f32; HALVE_LANES],
    ) = halve_generic;
}

#[inline(always)]
fn halve_generic<const PAIRS: usize>(
    filter: &HalfBand<PAIRS>,
    even: &[f32; HALVE_LANES],
    odd: &[f32],
    output: &mut [f32; HALVE_LANES],
) {
    let odd = &odd[..2 * PAIRS + HALVE_LANES - 1];
    let mut sums = even.map(|sample| filter.centre * sample);
    for (pair, &weight) in filter.weights.iter().enumerate() {
        // The two samples of a pair are equally far from the output, so they
        // have the same weight and can be added before multiplying.
        let after = &odd[PAIRS + pair..][..HALVE_LANES];
        let before = &odd[PAIRS - 1 - pair..][..HALVE_LANES];
        for lane in 0..HALVE_LANES {
            let both = after[lane].algebraic_add(before[lane]);
            sums[lane] = sums[lane].algebraic_add(weight.algebraic_mul(both));
        }
    }
    *output = sums;
}

for_this_cpu! {
    /// Apply a long filter to two blocks of input, and change the rate.
    ///
    /// The second block starts [`Spectrum::step`] samples after the first.
    /// `output` gets the new samples of both.
    fn spectral<const UP, const DOWN>(
        spectrum: &Spectrum<UP, DOWN>,
        input: &[f32],
        output: &mut [f32],
    ) = spectral_generic;
}

#[inline(always)]
fn spectral_generic<const UP: usize, const DOWN: usize>(
    spectrum: &Spectrum<UP, DOWN>,
    input: &[f32],
    output: &mut [f32],
) {
    let len = Spectrum::<UP, DOWN>::INPUT;
    let step = spectrum.step();
    let (mut a, mut b) = (Buffer::ZERO, Buffer::ZERO);

    // A transform works on complex numbers, but audio is real. So one block goes
    // into the real part and another into the imaginary part. The filter is
    // symmetric, which makes its spectrum real, so they never mix.
    a.re[..len].copy_from_slice(&input[..len]);
    a.im[..len].copy_from_slice(&input[step..][..len]);
    let [frequencies, filtered] = fft::forward(len, &mut a, &mut b);

    let (low, high) = spectrum.gains.split_at(fft::SMALL);
    for (from, to) in [
        (&frequencies.re, &mut filtered.re),
        (&frequencies.im, &mut filtered.im),
    ] {
        let (from_low, from_high) = from.split_at(fft::SMALL);
        let (to_low, to_high) = to.split_at_mut(fft::SMALL);
        for i in 0..fft::SMALL {
            if UP == 1 {
                // Halving the rate folds the upper half of the frequencies onto
                // the lower half. The filter has removed what would be in the
                // way.
                let kept = from_low[i].algebraic_mul(low[i]);
                to_low[i] = kept.algebraic_add(from_high[i].algebraic_mul(high[i]));
            } else {
                // Doubling it repeats all frequencies, and the filter removes
                // the copy.
                to_low[i] = from_low[i] * low[i];
                to_high[i] = from_low[i] * high[i];
            }
        }
    }
    let [result, _] = fft::inverse(len * UP / DOWN, filtered, frequencies);

    let skip = spectrum.overlap * UP / DOWN;
    let (first, second) = output.split_at_mut(step * UP / DOWN);
    first.copy_from_slice(&result.re[skip..][..first.len()]);
    second.copy_from_slice(&result.im[skip..][..second.len()]);
}
