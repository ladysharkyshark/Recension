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

use crate::{
    fft::{self, Buffer, position},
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
        #[allow(unsafe_code)] // The only place in the crate.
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

/// Apply a long filter to two blocks of input, and change the rate.
///
/// The second block starts [`Spectrum::step`] samples after the first. `output`
/// gets the new samples of both.
pub(crate) fn spectral<const UP: usize, const DOWN: usize>(
    spectrum: &Spectrum<UP, DOWN>,
    input: &[f32],
    output: &mut [f32],
) {
    let from_len = Spectrum::<UP, DOWN>::INPUT;
    let step = spectrum.step();
    let (mut a, mut b) = (Buffer::ZERO, Buffer::ZERO);

    // A transform works on complex numbers, but audio is real. So one block goes
    // into the real part and another into the imaginary part. The filter is
    // symmetric, which makes its spectrum real, so they never mix.
    a.re[..from_len].copy_from_slice(&input[..from_len]);
    a.im[..from_len].copy_from_slice(&input[step..][..from_len]);
    let [from, to] = fft::forward(Spectrum::<UP, DOWN>::FORWARD, &mut a, &mut b);

    // `inverse` wants the parts swapped.
    keep_low::<UP, DOWN>(spectrum, &from.re, &mut to.im);
    keep_low::<UP, DOWN>(spectrum, &from.im, &mut to.re);
    let [result, _] = fft::inverse(Spectrum::<UP, DOWN>::INVERSE, to, from);

    let skip = spectrum.overlap / DOWN * UP;
    let (first, second) = output.split_at_mut(step / DOWN * UP);
    first.copy_from_slice(&result.im[skip..][..first.len()]);
    second.copy_from_slice(&result.re[skip..][..second.len()]);
}

for_this_cpu! {
    /// Filter all frequencies that both rates can hold, and leave out the others.
    ///
    /// The low ones are at the start, and their negative twins at the end. So a
    /// different length means that there is a gap in the middle, or an overlap.
    fn keep_low<const UP, const DOWN>(
        spectrum: &Spectrum<UP, DOWN>,
        from: &[f32; fft::LONGEST],
        to: &mut [f32; fft::LONGEST],
    ) = keep_low_generic;
}

#[inline(always)]
fn keep_low_generic<const UP: usize, const DOWN: usize>(
    spectrum: &Spectrum<UP, DOWN>,
    from: &[f32; fft::LONGEST],
    to: &mut [f32; fft::LONGEST],
) {
    let (from_len, to_len) = (Spectrum::<UP, DOWN>::INPUT, Spectrum::<UP, DOWN>::OUTPUT);
    let gains = &spectrum.gains[..from_len];
    let (from, to) = (&from[..from_len], &mut to[..to_len]);

    let half = from_len.min(to_len) / 2;
    // `position` moves frequencies around in groups of 16.
    let whole = half / 16 * 16;
    to[whole..to_len - whole].fill(0.0);
    for ((to, from), gain) in to.iter_mut().zip(from).zip(gains).take(whole) {
        *to = from * gain;
    }
    let (to_end, from_end) = (&mut to[to_len - whole..], &from[from_len - whole..]);
    for ((to, from), gain) in to_end
        .iter_mut()
        .zip(from_end)
        .zip(&gains[from_len - whole..])
    {
        *to = from * gain;
    }
    for frequency in whole..half {
        let at = position(frequency);
        to[at] = from[at] * gains[at];
        let (from_at, to_at) = (
            position(from_len - 1 - frequency),
            position(to_len - 1 - frequency),
        );
        to[to_at] = from[from_at] * gains[from_at];
    }
}

pub(crate) use for_this_cpu;
