//! Fast Fourier transforms, for filters that are too long to apply directly.
//!
//! A transform turns samples into frequencies. There, a filter of any length is
//! a single multiplication per frequency. See section 13 of the maths guide.
//!
//! This is the [Cooley-Tukey algorithm][1] with four-way butterflies, arranged
//! like [Stockham's version][2]: every pass reads one buffer and writes the
//! other, from start to end. That gives long loops over neighbouring samples,
//! which LLVM can vectorize.
//!
//! [1]: https://en.wikipedia.org/wiki/Cooley%E2%80%93Tukey_FFT_algorithm
//! [2]: http://wwwa.pikara.ne.jp/okojisan/otfft-en/stockham1.html
//!
//! # Order
//!
//! In the second pass, that would leave loops of only four samples. So it writes
//! like the first pass does. This swaps some frequencies, always within a group
//! of 16. [`position`] says where each one is. [`inverse`] does the same steps
//! backwards, so it expects that order, and the samples come out in the right one.

use crate::math::{cos_pi, sin_pi};

/// The larger transform. The smaller one is half of it.
pub(crate) const LARGE: usize = 2048;
pub(crate) const SMALL: usize = LARGE / 2;

static LARGE_TWIDDLES: Twiddles<{ LARGE / 4 }> = Twiddles::new();
static SMALL_TWIDDLES: Twiddles<{ SMALL / 4 }> = Twiddles::new();

/// Complex numbers, with the real and imaginary parts apart.
#[derive(Clone)]
pub(crate) struct Buffer {
    pub(crate) re: [f32; LARGE],
    pub(crate) im: [f32; LARGE],
}

impl Buffer {
    pub(crate) const ZERO: Self = Self {
        re: [0.0; LARGE],
        im: [0.0; LARGE],
    };
}

/// Where [`forward`] puts a frequency: the last two base-4 digits are swapped.
pub(crate) const fn position(frequency: usize) -> usize {
    frequency & !15 | (frequency & 3) << 2 | frequency >> 2 & 3
}

/// Three rotations for each butterfly, each as a cosine and a sine.
type Rotations<'a> = [&'a [f32]; 6];

/// The rotations for a transform of `4 * QUARTER` samples.
struct Twiddles<const QUARTER: usize> {
    first: [[f32; QUARTER]; 6],
    /// The second pass uses every fourth one, four times.
    second: [[f32; QUARTER]; 6],
}

impl<const QUARTER: usize> Twiddles<QUARTER> {
    const fn new() -> Self {
        let mut new = Self {
            first: [[0.0; QUARTER]; 6],
            second: [[0.0; QUARTER]; 6],
        };
        let mut i = 0;
        while i < 3 * QUARTER {
            let (rotation, k) = (i / QUARTER, i % QUARTER);
            let half_turns = ((rotation + 1) * k) as f64 / (2 * QUARTER) as f64;
            new.first[2 * rotation][k] = cos_pi(half_turns) as f32;
            new.first[2 * rotation + 1][k] = -sin_pi(half_turns) as f32;
            i += 1;
        }
        let mut i = 0;
        while i < 6 * QUARTER {
            let (part, k) = (i / QUARTER, i % QUARTER);
            new.second[part][k] = new.first[part][k / 4 * 4];
            i += 1;
        }
        new
    }
}

/// The rotations for the first and second pass of a transform of `len`.
#[inline(always)]
fn twiddles(len: usize) -> [Rotations<'static>; 2] {
    if len == LARGE {
        [
            slices(&LARGE_TWIDDLES.first),
            slices(&LARGE_TWIDDLES.second),
        ]
    } else {
        [
            slices(&SMALL_TWIDDLES.first),
            slices(&SMALL_TWIDDLES.second),
        ]
    }
}

#[inline(always)]
fn slices<const QUARTER: usize>(rotations: &[[f32; QUARTER]; 6]) -> Rotations<'_> {
    let [a, b, c, d, e, f] = rotations;
    [a, b, c, d, e, f]
}

/// From samples to frequencies, in the order of [`position`].
///
/// `len` is [`LARGE`] or [`SMALL`]. Starts with `input`, and overwrites both
/// buffers. Returns the one with the result first.
#[inline(always)]
pub(crate) fn forward<'a>(
    len: usize,
    input: &'a mut Buffer,
    scratch: &'a mut Buffer,
) -> [&'a mut Buffer; 2] {
    let (mut from, mut to) = (input, scratch);
    let twiddles = twiddles(len);

    for rotations in twiddles {
        let (re, im) = (quarters(&from.re, len), quarters(&from.im, len));
        let (to_re, _) = to.re[..len].as_chunks_mut();
        let (to_im, _) = to.im[..len].as_chunks_mut();
        spread(re, im, rotations, to_re, to_im);
        (from, to) = (to, from);
    }

    // Each pass splits every group in four. `size` is a quarter of the result.
    let mut size = 16;
    while 4 * size <= len {
        let (re, im) = (quarters(&from.re, len), quarters(&from.im, len));
        for start in (0..len / 4).step_by(size) {
            let [re0, re1, re2, re3] = quarters_mut(&mut to.re[4 * start..], 4 * size);
            let [im0, im1, im2, im3] = quarters_mut(&mut to.im[4 * start..], 4 * size);
            group::<false>(
                [
                    &re[0][start..][..size],
                    &re[1][start..][..size],
                    &re[2][start..][..size],
                    &re[3][start..][..size],
                ],
                [
                    &im[0][start..][..size],
                    &im[1][start..][..size],
                    &im[2][start..][..size],
                    &im[3][start..][..size],
                ],
                rotations_at(twiddles[0], start),
                re0,
                re1,
                re2,
                re3,
                im0,
                im1,
                im2,
                im3,
            );
        }
        (from, to) = (to, from);
        size *= 4;
    }

    if size < len {
        halves(&from.re[..len], &mut to.re[..len]);
        halves(&from.im[..len], &mut to.im[..len]);
        (from, to) = (to, from);
    }
    [from, to]
}

/// From frequencies back to samples, times `len`. The mirror image of
/// [`forward`].
#[inline(always)]
pub(crate) fn inverse<'a>(
    len: usize,
    input: &'a mut Buffer,
    scratch: &'a mut Buffer,
) -> [&'a mut Buffer; 2] {
    let (mut from, mut to) = (input, scratch);
    let twiddles = twiddles(len);

    let mut size = 4_usize.pow(len.ilog2() / 2);
    if size < len {
        halves(&from.re[..len], &mut to.re[..len]);
        halves(&from.im[..len], &mut to.im[..len]);
        (from, to) = (to, from);
    }

    while size > 16 {
        size /= 4;
        let [re0, re1, re2, re3] = quarters_mut(&mut to.re, len);
        let [im0, im1, im2, im3] = quarters_mut(&mut to.im, len);
        for start in (0..len / 4).step_by(size) {
            let range = start..start + size;
            group::<true>(
                quarters(&from.re[4 * start..], 4 * size),
                quarters(&from.im[4 * start..], 4 * size),
                rotations_at(twiddles[0], start),
                &mut re0[range.clone()],
                &mut re1[range.clone()],
                &mut re2[range.clone()],
                &mut re3[range.clone()],
                &mut im0[range.clone()],
                &mut im1[range.clone()],
                &mut im2[range.clone()],
                &mut im3[range],
            );
        }
        (from, to) = (to, from);
    }

    for rotations in [twiddles[1], twiddles[0]] {
        let [re0, re1, re2, re3] = quarters_mut(&mut to.re, len);
        let [im0, im1, im2, im3] = quarters_mut(&mut to.im, len);
        let (re, _) = from.re[..len].as_chunks();
        let (im, _) = from.im[..len].as_chunks();
        gather(re, im, rotations, re0, re1, re2, re3, im0, im1, im2, im3);
        (from, to) = (to, from);
    }
    [from, to]
}

// The loops. LLVM only vectorizes them if it knows that no output overlaps
// anything else. It knows that for `&mut` parameters, but not for `&mut`s in an
// array. That is why the outputs are all separate.
//
// The arrays are also taken apart by hand. With `map` and closures, the speed
// depended on what else was in the program, and was often half.

/// Butterflies that read four quarters and write groups of four.
#[inline(always)]
fn spread(
    re: [&[f32]; 4],
    im: [&[f32]; 4],
    rotations: Rotations<'_>,
    to_re: &mut [[f32; 4]],
    to_im: &mut [[f32; 4]],
) {
    let len = to_re.len();
    let to_im = &mut to_im[..len];
    let [a0, a1, a2, a3] = re;
    let [b0, b1, b2, b3] = im;
    let (a0, a1, a2, a3) = (&a0[..len], &a1[..len], &a2[..len], &a3[..len]);
    let (b0, b1, b2, b3) = (&b0[..len], &b1[..len], &b2[..len], &b3[..len]);
    let [r0, r1, r2, r3, r4, r5] = rotations;
    let (r0, r1, r2) = (&r0[..len], &r1[..len], &r2[..len]);
    let (r3, r4, r5) = (&r3[..len], &r4[..len], &r5[..len]);
    for i in 0..len {
        (to_re[i], to_im[i]) = butterfly(
            [a0[i], a1[i], a2[i], a3[i]],
            [b0[i], b1[i], b2[i], b3[i]],
            [r0[i], r1[i], r2[i], r3[i], r4[i], r5[i]],
        );
    }
}

/// The opposite of [`spread`].
#[expect(clippy::too_many_arguments, reason = "explained above")]
#[inline(always)]
fn gather(
    re: &[[f32; 4]],
    im: &[[f32; 4]],
    rotations: Rotations<'_>,
    re0: &mut [f32],
    re1: &mut [f32],
    re2: &mut [f32],
    re3: &mut [f32],
    im0: &mut [f32],
    im1: &mut [f32],
    im2: &mut [f32],
    im3: &mut [f32],
) {
    let len = re.len();
    let im = &im[..len];
    let [r0, r1, r2, r3, r4, r5] = rotations;
    let (r0, r1, r2) = (&r0[..len], &r1[..len], &r2[..len]);
    let (r3, r4, r5) = (&r3[..len], &r4[..len], &r5[..len]);
    let (re0, re1, re2, re3) = (
        &mut re0[..len],
        &mut re1[..len],
        &mut re2[..len],
        &mut re3[..len],
    );
    let (im0, im1, im2, im3) = (
        &mut im0[..len],
        &mut im1[..len],
        &mut im2[..len],
        &mut im3[..len],
    );
    for i in 0..len {
        (
            [re0[i], re1[i], re2[i], re3[i]],
            [im0[i], im1[i], im2[i], im3[i]],
        ) = inverse_butterfly(re[i], im[i], [r0[i], r1[i], r2[i], r3[i], r4[i], r5[i]]);
    }
}

/// Butterflies that all use the same rotations.
#[expect(clippy::too_many_arguments, reason = "explained above")]
#[inline(always)]
fn group<const INVERSE: bool>(
    re: [&[f32]; 4],
    im: [&[f32]; 4],
    rotations: [f32; 6],
    re0: &mut [f32],
    re1: &mut [f32],
    re2: &mut [f32],
    re3: &mut [f32],
    im0: &mut [f32],
    im1: &mut [f32],
    im2: &mut [f32],
    im3: &mut [f32],
) {
    let len = re0.len();
    let [a0, a1, a2, a3] = re;
    let [b0, b1, b2, b3] = im;
    let (a0, a1, a2, a3) = (&a0[..len], &a1[..len], &a2[..len], &a3[..len]);
    let (b0, b1, b2, b3) = (&b0[..len], &b1[..len], &b2[..len], &b3[..len]);
    let (re1, re2, re3) = (&mut re1[..len], &mut re2[..len], &mut re3[..len]);
    let (im0, im1, im2, im3) = (
        &mut im0[..len],
        &mut im1[..len],
        &mut im2[..len],
        &mut im3[..len],
    );
    for i in 0..len {
        let (re, im) = ([a0[i], a1[i], a2[i], a3[i]], [b0[i], b1[i], b2[i], b3[i]]);
        (
            [re0[i], re1[i], re2[i], re3[i]],
            [im0[i], im1[i], im2[i], im3[i]],
        ) = if INVERSE {
            inverse_butterfly(re, im, rotations)
        } else {
            butterfly(re, im, rotations)
        };
    }
}

/// The last step, if the length isn't a power of four: sums and differences.
#[inline(always)]
fn halves(from: &[f32], to: &mut [f32]) {
    let half = to.len() / 2;
    let (a, b) = from.split_at(half);
    let (sum, difference) = to.split_at_mut(half);
    for (((a, b), sum), difference) in a.iter().zip(b).zip(sum).zip(difference) {
        *sum = a + b;
        *difference = a - b;
    }
}

/// A transform of four numbers, and then the rotations.
#[inline(always)]
fn butterfly(re: [f32; 4], im: [f32; 4], r: [f32; 6]) -> ([f32; 4], [f32; 4]) {
    let (sum_re, sum_im) = (re[0] + re[2], im[0] + im[2]);
    let (diff_re, diff_im) = (re[0] - re[2], im[0] - im[2]);
    let (odd_sum_re, odd_sum_im) = (re[1] + re[3], im[1] + im[3]);
    let (odd_diff_re, odd_diff_im) = (re[1] - re[3], im[1] - im[3]);

    // Multiplying by -i swaps the parts and flips one sign.
    let (re1, im1) = rotate(diff_re + odd_diff_im, diff_im - odd_diff_re, r[0], r[1]);
    let (re2, im2) = rotate(sum_re - odd_sum_re, sum_im - odd_sum_im, r[2], r[3]);
    let (re3, im3) = rotate(diff_re - odd_diff_im, diff_im + odd_diff_re, r[4], r[5]);
    (
        [sum_re + odd_sum_re, re1, re2, re3],
        [sum_im + odd_sum_im, im1, im2, im3],
    )
}

/// Undoes [`butterfly`], and multiplies by 4.
#[inline(always)]
fn inverse_butterfly(re: [f32; 4], im: [f32; 4], r: [f32; 6]) -> ([f32; 4], [f32; 4]) {
    let (re1, im1) = rotate(re[1], im[1], r[0], -r[1]);
    let (re2, im2) = rotate(re[2], im[2], r[2], -r[3]);
    let (re3, im3) = rotate(re[3], im[3], r[4], -r[5]);

    let (sum_re, sum_im) = (re[0] + re2, im[0] + im2);
    let (diff_re, diff_im) = (re[0] - re2, im[0] - im2);
    let (odd_sum_re, odd_sum_im) = (re1 + re3, im1 + im3);
    let (odd_diff_re, odd_diff_im) = (re1 - re3, im1 - im3);
    (
        [
            sum_re + odd_sum_re,
            diff_re - odd_diff_im,
            sum_re - odd_sum_re,
            diff_re + odd_diff_im,
        ],
        [
            sum_im + odd_sum_im,
            diff_im + odd_diff_re,
            sum_im - odd_sum_im,
            diff_im - odd_diff_re,
        ],
    )
}

#[inline(always)]
fn rotations_at(rotations: Rotations<'_>, i: usize) -> [f32; 6] {
    let [a, b, c, d, e, f] = rotations;
    [a[i], b[i], c[i], d[i], e[i], f[i]]
}

/// Complex multiplication.
#[inline(always)]
fn rotate(re: f32, im: f32, cos: f32, sin: f32) -> (f32, f32) {
    (
        re.algebraic_mul(cos).algebraic_sub(im.algebraic_mul(sin)),
        re.algebraic_mul(sin).algebraic_add(im.algebraic_mul(cos)),
    )
}

#[inline(always)]
fn quarters(all: &[f32], len: usize) -> [&[f32]; 4] {
    let (a, rest) = all[..len].split_at(len / 4);
    let (b, rest) = rest.split_at(len / 4);
    let (c, d) = rest.split_at(len / 4);
    [a, b, c, d]
}

#[inline(always)]
fn quarters_mut(all: &mut [f32], len: usize) -> [&mut [f32]; 4] {
    let (a, rest) = all[..len].split_at_mut(len / 4);
    let (b, rest) = rest.split_at_mut(len / 4);
    let (c, d) = rest.split_at_mut(len / 4);
    [a, b, c, d]
}

/// The spectrum of something symmetric around 0, in `f64` and slowly.
///
/// `half[i]` is the value at both `i` and `-i`. The result is real and symmetric
/// as well. For building tables at compile time.
pub(crate) const fn symmetric_spectrum(half: &[f64; LARGE / 2]) -> [f64; LARGE] {
    // Both `i` and `-i`, with every index's bits in reverse.
    let bits = LARGE.ilog2();
    let (mut re, mut im) = ([0.0; LARGE], [0.0; LARGE]);
    let mut i = 0;
    while i < LARGE / 2 {
        re[i.reverse_bits() >> (usize::BITS - bits)] = half[i];
        re[((LARGE - i) % LARGE).reverse_bits() >> (usize::BITS - bits)] = half[i];
        i += 1;
    }

    // The textbook version, with butterflies of two.
    let mut size = 1;
    while size < LARGE {
        let mut k = 0;
        while k < size {
            let half_turns = k as f64 / size as f64;
            let (cos, sin) = (cos_pi(half_turns), -sin_pi(half_turns));
            let mut a = k;
            while a < LARGE {
                let b = a + size;
                let (rotated_re, rotated_im) =
                    (re[b] * cos - im[b] * sin, re[b] * sin + im[b] * cos);
                (re[b], im[b]) = (re[a] - rotated_re, im[a] - rotated_im);
                (re[a], im[a]) = (re[a] + rotated_re, im[a] + rotated_im);
                a += 2 * size;
            }
            k += 1;
        }
        size *= 2;
    }
    re
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{boxed::Box, f64::consts::PI, vec::Vec};

    /// Some samples without any pattern.
    fn samples() -> Box<Buffer> {
        let mut buffer = Box::new(Buffer::ZERO);
        for i in 0..LARGE {
            buffer.re[i] = ((i * i * 7 + i * 13) % 101) as f32 / 101.0 - 0.5;
            buffer.im[i] = ((i * i * 3 + i * 29) % 103) as f32 / 103.0 - 0.5;
        }
        buffer
    }

    #[test]
    fn forward_matches_the_definition() {
        for len in [SMALL, LARGE] {
            let input = samples();
            let (mut a, mut b) = (input.clone(), Box::new(Buffer::ZERO));
            let [result, _] = forward(len, &mut a, &mut b);

            let turn: Vec<(f64, f64)> = (0..len)
                .map(|i| (-2.0 * PI * i as f64 / len as f64).sin_cos())
                .collect();
            for frequency in (0..len).step_by(7) {
                let (mut re, mut im) = (0.0, 0.0);
                for i in 0..len {
                    let (sin, cos) = turn[frequency * i % len];
                    let (x, y) = (f64::from(input.re[i]), f64::from(input.im[i]));
                    re += x * cos - y * sin;
                    im += x * sin + y * cos;
                }
                let at = position(frequency);
                assert!(
                    (f64::from(result.re[at]) - re).abs() < 1e-4,
                    "{len}: {frequency}"
                );
                assert!(
                    (f64::from(result.im[at]) - im).abs() < 1e-4,
                    "{len}: {frequency}"
                );
            }
        }
    }

    #[test]
    fn inverse_undoes_forward() {
        for len in [SMALL, LARGE] {
            let input = samples();
            let (mut a, mut b) = (input.clone(), Box::new(Buffer::ZERO));
            let [a, b] = forward(len, &mut a, &mut b);
            let [result, _] = inverse(len, a, b);
            for i in 0..len {
                assert!((result.re[i] / len as f32 - input.re[i]).abs() < 1e-6);
                assert!((result.im[i] / len as f32 - input.im[i]).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn symmetric_spectrum_matches_the_definition() {
        let mut half = [0.0; LARGE / 2];
        for (i, value) in half.iter_mut().enumerate().take(50) {
            *value = 1.0 / (i + 1) as f64;
        }
        let spectrum = symmetric_spectrum(&half);
        for frequency in (0..LARGE).step_by(5) {
            let expected: f64 = (1..50)
                .map(|i| 2.0 * half[i] * (2.0 * PI * (i * frequency) as f64 / LARGE as f64).cos())
                .sum();
            assert!((spectrum[frequency] - half[0] - expected).abs() < 1e-11);
        }
    }
}
