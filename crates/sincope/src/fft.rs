//! Fast Fourier transforms, for filters that are too long to apply directly.
//!
//! A transform turns samples into frequencies. There, a filter of any length is
//! a single multiplication per frequency. See section 13 of the maths guide.
//!
//! This is the [Cooley-Tukey algorithm][1], arranged like [Stockham's version][2]:
//! every pass reads one buffer and writes the other. Each one does many small
//! transforms, the *butterflies*. Most have four inputs, which is fastest, and
//! 2, 3, 5 and 7 cover the lengths that aren't powers of four. The butterflies
//! next to each other are independent, so LLVM can vectorize them.
//!
//! [1]: https://en.wikipedia.org/wiki/Cooley%E2%80%93Tukey_FFT_algorithm
//! [2]: http://wwwa.pikara.ne.jp/okojisan/otfft-en/stockham1.html
//!
//! # Order
//!
//! In the second pass, that would leave only four butterflies next to each other.
//! So it writes like the first pass does. This swaps some frequencies, always
//! within a group of 16. [`position`] says where each one is. [`inverse`] does the
//! same steps backwards, so it expects that order, and the samples come out in the
//! right one.
//!
//! # Speed
//!
//! Every pass is a function of its own for [`for_this_cpu`]. In one large
//! function, LLVM vectorizes some of them badly.

use crate::{
    kernel::for_this_cpu,
    math::{cos_pi, sin_pi},
};

/// The longest transform.
pub(crate) const LONGEST: usize = 2560;

/// Complex numbers, with the real and imaginary parts apart.
#[derive(Clone)]
pub(crate) struct Buffer {
    pub(crate) re: [f32; LONGEST],
    pub(crate) im: [f32; LONGEST],
}

impl Buffer {
    pub(crate) const ZERO: Self = Self {
        re: [0.0; LONGEST],
        im: [0.0; LONGEST],
    };
}

/// Where [`forward`] puts a frequency: the last two base-4 digits are swapped.
pub(crate) const fn position(frequency: usize) -> usize {
    frequency & !15 | (frequency & 3) << 2 | frequency >> 2 & 3
}

/// Three rotations for each butterfly, each as a cosine and a sine.
type Rotations<'a> = [&'a [f32]; 6];

/// What a transform of one length needs.
#[derive(Debug)]
pub(crate) struct Plan {
    len: usize,
    /// The rotations of the first pass and then the second, six parts each. A
    /// part has `len / 4` numbers.
    first_two: [[f32; LONGEST]; 3],
    /// All `len` rotations, for the other passes.
    cos: [f32; LONGEST],
    sin: [f32; LONGEST],
    /// The sizes of the butterflies in the other passes, and then ones.
    sizes: [usize; 8],
}

impl Plan {
    /// `len` must be 16 times any product of 2, 3, 5 and 7.
    pub(crate) const fn new(len: usize) -> Self {
        assert!(
            len.is_multiple_of(16) && len <= LONGEST,
            "unsupported transform length"
        );
        let (mut cos, mut sin) = ([0.0; LONGEST], [0.0; LONGEST]);
        let mut i = 0;
        while i < len {
            cos[i] = cos_pi(2.0 * i as f64 / len as f64) as f32;
            i += 1;
        }
        // The negative sine is the cosine a quarter turn later.
        let mut i = 0;
        while i < len {
            sin[i] = cos[(i + len / 4) % len];
            i += 1;
        }

        let mut first_two = [[0.0; LONGEST]; 3];
        let part = len / 4;
        let mut i = 0;
        while i < 3 * part {
            let (rotation, k) = (i / part, i % part);
            // The second pass uses every fourth one, four times.
            let (first, second) = ((rotation + 1) * k, (rotation + 1) * (k / 4 * 4));
            let mut at = 2 * rotation * part + k;
            first_two[at / LONGEST][at % LONGEST] = cos[first];
            at += part;
            first_two[at / LONGEST][at % LONGEST] = sin[first];
            at += 5 * part;
            first_two[at / LONGEST][at % LONGEST] = cos[second];
            at += part;
            first_two[at / LONGEST][at % LONGEST] = sin[second];
            i += 1;
        }

        let (mut sizes, mut count) = ([1; 8], 0);
        let mut left = len / 16;
        while left > 1 {
            let size = if left.is_multiple_of(4) {
                4
            } else if left.is_multiple_of(2) {
                2
            } else if left.is_multiple_of(3) {
                3
            } else if left.is_multiple_of(5) {
                5
            } else {
                7
            };
            assert!(
                left.is_multiple_of(size),
                "transforms only work for products of 2, 3, 5 and 7"
            );
            sizes[count] = size;
            count += 1;
            left /= size;
        }
        Self {
            len,
            first_two,
            cos,
            sin,
            sizes,
        }
    }

    /// The rotations of one butterfly in the other passes.
    #[inline(always)]
    fn turns<const SIZE: usize>(&self, start: usize) -> [[f32; SIZE]; 2] {
        let (mut cos, mut sin) = ([0.0; SIZE], [0.0; SIZE]);
        for k in 0..SIZE {
            (cos[k], sin[k]) = (self.cos[k * start], self.sin[k * start]);
        }
        [cos, sin]
    }

    /// The rotations of the first pass (0) or the second (1).
    #[inline(always)]
    fn rotations(&self, pass: usize) -> Rotations<'_> {
        let part = self.len / 4;
        let all = &self.first_two.as_flattened()[6 * part * pass..][..6 * part];
        let (a, rest) = all.split_at(part);
        let (b, rest) = rest.split_at(part);
        let (c, rest) = rest.split_at(part);
        let (d, rest) = rest.split_at(part);
        let (e, f) = rest.split_at(part);
        [a, b, c, d, e, f]
    }
}

/// From samples to frequencies, in the order of [`position`].
///
/// Starts with `input`, and overwrites both buffers. Returns the one with the
/// result first.
pub(crate) fn forward<'a>(
    plan: &Plan,
    input: &'a mut Buffer,
    scratch: &'a mut Buffer,
) -> [&'a mut Buffer; 2] {
    let (mut from, mut to) = (input, scratch);
    spread::<0>(plan, from, to);
    spread::<1>(plan, to, from);

    // The frequencies that are finished so far.
    let mut done = 16;
    for size in plan.sizes {
        match size {
            2 => split::<2>(plan, done, from, to),
            3 => split::<3>(plan, done, from, to),
            4 => split::<4>(plan, done, from, to),
            5 => split::<5>(plan, done, from, to),
            7 => split::<7>(plan, done, from, to),
            _ => break,
        }
        (from, to) = (to, from);
        done *= size;
    }
    [from, to]
}

/// From frequencies back to samples, times the length. The mirror image of
/// [`forward`].
///
/// The real and imaginary parts have to be swapped, and so are the ones that it
/// returns. That way, it can use the same butterflies as [`forward`].
pub(crate) fn inverse<'a>(
    plan: &Plan,
    input: &'a mut Buffer,
    scratch: &'a mut Buffer,
) -> [&'a mut Buffer; 2] {
    let (mut from, mut to) = (input, scratch);

    let mut done = plan.len;
    for size in plan.sizes.into_iter().rev() {
        done /= size;
        match size {
            2 => join::<2>(plan, done, from, to),
            3 => join::<3>(plan, done, from, to),
            4 => join::<4>(plan, done, from, to),
            5 => join::<5>(plan, done, from, to),
            7 => join::<7>(plan, done, from, to),
            _ => continue,
        }
        (from, to) = (to, from);
    }

    gather::<1>(plan, from, to);
    gather::<0>(plan, to, from);
    [from, to]
}

for_this_cpu! {
    /// The first (0) or second (1) pass of [`forward`].
    fn spread<const PASS>(plan: &Plan, from: &Buffer, to: &mut Buffer) = spread_generic;
}

#[inline(always)]
fn spread_generic<const PASS: usize>(plan: &Plan, from: &Buffer, to: &mut Buffer) {
    let len = plan.len;
    let (re, im) = (quarters(&from.re[..len]), quarters(&from.im[..len]));
    let (to_re, _) = to.re[..len].as_chunks_mut();
    let (to_im, _) = to.im[..len].as_chunks_mut();
    spread_loop(re, im, plan.rotations(PASS), to_re, to_im);
}

for_this_cpu! {
    /// The opposite of [`spread`].
    fn gather<const PASS>(plan: &Plan, from: &Buffer, to: &mut Buffer) = gather_generic;
}

#[inline(always)]
fn gather_generic<const PASS: usize>(plan: &Plan, from: &Buffer, to: &mut Buffer) {
    let len = plan.len;
    let [re0, re1, re2, re3] = quarters_mut(&mut to.re[..len]);
    let [im0, im1, im2, im3] = quarters_mut(&mut to.im[..len]);
    let (re, _) = from.re[..len].as_chunks();
    let (im, _) = from.im[..len].as_chunks();
    let rotations = plan.rotations(PASS);
    gather_loop(re, im, rotations, re0, re1, re2, re3, im0, im1, im2, im3);
}

for_this_cpu! {
    /// Another pass of [`forward`], with butterflies of `SIZE`.
    fn split<const SIZE>(plan: &Plan, done: usize, from: &Buffer, to: &mut Buffer) = split_generic;
}

#[inline(always)]
fn split_generic<const SIZE: usize>(plan: &Plan, done: usize, from: &Buffer, to: &mut Buffer) {
    let part = plan.len / SIZE;
    for start in (0..part).step_by(done) {
        let rotations = plan.turns::<SIZE>(start);
        for i in (0..done).step_by(LANES) {
            let (re, im) = load::<SIZE>(from, start + i, part);
            let (mut to_re, mut to_im) = ([[0.0; LANES]; SIZE], [[0.0; LANES]; SIZE]);
            for lane in 0..LANES {
                let (re, im) = butterfly(at_lane(&re, lane), at_lane(&im, lane));
                let (re, im) = rotate_all(re, im, rotations);
                for k in 0..SIZE {
                    (to_re[k][lane], to_im[k][lane]) = (re[k], im[k]);
                }
            }
            store(to, SIZE * start + i, done, &to_re, &to_im);
        }
    }
}

for_this_cpu! {
    /// The opposite of [`split`].
    fn join<const SIZE>(plan: &Plan, done: usize, from: &Buffer, to: &mut Buffer) = join_generic;
}

#[inline(always)]
fn join_generic<const SIZE: usize>(plan: &Plan, done: usize, from: &Buffer, to: &mut Buffer) {
    let part = plan.len / SIZE;
    for start in (0..part).step_by(done) {
        let rotations = plan.turns::<SIZE>(start);
        for i in (0..done).step_by(LANES) {
            let (re, im) = load::<SIZE>(from, SIZE * start + i, done);
            let (mut to_re, mut to_im) = ([[0.0; LANES]; SIZE], [[0.0; LANES]; SIZE]);
            for lane in 0..LANES {
                let (re, im) = rotate_all(at_lane(&re, lane), at_lane(&im, lane), rotations);
                let (re, im) = butterfly(re, im);
                for k in 0..SIZE {
                    (to_re[k][lane], to_im[k][lane]) = (re[k], im[k]);
                }
            }
            store(to, start + i, part, &to_re, &to_im);
        }
    }
}

// The loops of the first two passes. LLVM only vectorizes them if it knows that no output overlaps
// anything else. It knows that for `&mut` parameters, but not for `&mut`s in an
// array. That is why the outputs are all separate.
//
// The arrays are also taken apart by hand. With `map` and closures, the speed
// depended on what else was in the program, and was often half.

/// Butterflies that read four quarters and write groups of four.
#[inline(always)]
fn spread_loop(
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
        let (re, im) = butterfly([a0[i], a1[i], a2[i], a3[i]], [b0[i], b1[i], b2[i], b3[i]]);
        let rotations = [[1.0, r0[i], r2[i], r4[i]], [0.0, r1[i], r3[i], r5[i]]];
        (to_re[i], to_im[i]) = rotate_all(re, im, rotations);
    }
}

/// The opposite of [`spread_loop`].
#[expect(clippy::too_many_arguments, reason = "explained above")]
#[inline(always)]
fn gather_loop(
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
        let rotations = [[1.0, r0[i], r2[i], r4[i]], [0.0, r1[i], r3[i], r5[i]]];
        let (re, im) = rotate_all(re[i], im[i], rotations);
        (
            [re0[i], re1[i], re2[i], re3[i]],
            [im0[i], im1[i], im2[i], im3[i]],
        ) = butterfly(re, im);
    }
}

/// A transform of `SIZE` numbers.
#[inline(always)]
fn butterfly<const SIZE: usize>(re: [f32; SIZE], im: [f32; SIZE]) -> ([f32; SIZE], [f32; SIZE]) {
    let (mut to_re, mut to_im) = ([0.0; SIZE], [0.0; SIZE]);
    if SIZE == 2 {
        (to_re[0], to_im[0]) = (re[0] + re[1], im[0] + im[1]);
        (to_re[1], to_im[1]) = (re[0] - re[1], im[0] - im[1]);
    } else if SIZE == 4 {
        let (sum_re, sum_im) = (re[0] + re[2], im[0] + im[2]);
        let (diff_re, diff_im) = (re[0] - re[2], im[0] - im[2]);
        let (odd_sum_re, odd_sum_im) = (re[1] + re[3], im[1] + im[3]);
        let (odd_diff_re, odd_diff_im) = (re[1] - re[3], im[1] - im[3]);
        // Multiplying by -i swaps the parts and flips one sign.
        (to_re[0], to_im[0]) = (sum_re + odd_sum_re, sum_im + odd_sum_im);
        (to_re[1], to_im[1]) = (diff_re + odd_diff_im, diff_im - odd_diff_re);
        (to_re[2], to_im[2]) = (sum_re - odd_sum_re, sum_im - odd_sum_im);
        (to_re[3], to_im[3]) = (diff_re - odd_diff_im, diff_im + odd_diff_re);
    } else {
        // Numbers at the same distance from both ends are multiplied with the
        // same cosine and with opposite sines. So add and subtract them first.
        // The results come in such pairs as well.
        let turns = const { &Turns::<SIZE>::NEW };
        (to_re[0], to_im[0]) = (re[0], im[0]);
        for k in 1..=SIZE / 2 {
            to_re[0] += re[k] + re[SIZE - k];
            to_im[0] += im[k] + im[SIZE - k];
        }
        for j in 1..=SIZE / 2 {
            let (mut even_re, mut even_im) = (re[0], im[0]);
            let (mut odd_re, mut odd_im) = (0.0_f32, 0.0_f32);
            for k in 1..=SIZE / 2 {
                let (cos, sin) = turns.0[j * k % SIZE];
                even_re = even_re.algebraic_add((re[k] + re[SIZE - k]).algebraic_mul(cos));
                even_im = even_im.algebraic_add((im[k] + im[SIZE - k]).algebraic_mul(cos));
                odd_re = odd_re.algebraic_sub((im[k] - im[SIZE - k]).algebraic_mul(sin));
                odd_im = odd_im.algebraic_add((re[k] - re[SIZE - k]).algebraic_mul(sin));
            }
            (to_re[j], to_im[j]) = (even_re + odd_re, even_im + odd_im);
            (to_re[SIZE - j], to_im[SIZE - j]) = (even_re - odd_re, even_im - odd_im);
        }
    }
    (to_re, to_im)
}

/// The cosine and sine of every turn by `k / SIZE`.
struct Turns<const SIZE: usize>([(f32, f32); SIZE]);

impl<const SIZE: usize> Turns<SIZE> {
    const NEW: Self = {
        let (mut turns, mut k) = ([(0.0, 0.0); SIZE], 0);
        while k < SIZE {
            let half_turns = 2.0 * k as f64 / SIZE as f64;
            turns[k] = (cos_pi(half_turns) as f32, -sin_pi(half_turns) as f32);
            k += 1;
        }
        Self(turns)
    };
}

/// Complex multiplication of all but the first number, which never turns.
#[inline(always)]
fn rotate_all<const SIZE: usize>(
    mut re: [f32; SIZE],
    mut im: [f32; SIZE],
    [cos, sin]: [[f32; SIZE]; 2],
) -> ([f32; SIZE], [f32; SIZE]) {
    for k in 1..SIZE {
        (re[k], im[k]) = rotate(re[k], im[k], cos[k], sin[k]);
    }
    (re, im)
}

#[inline(always)]
fn rotate(re: f32, im: f32, cos: f32, sin: f32) -> (f32, f32) {
    (
        re.algebraic_mul(cos).algebraic_sub(im.algebraic_mul(sin)),
        re.algebraic_mul(sin).algebraic_add(im.algebraic_mul(cos)),
    )
}

/// How many butterflies to do at once, after the first two passes.
const LANES: usize = 8;

#[inline(always)]
fn at_lane<const SIZE: usize>(all: &[[f32; LANES]; SIZE], lane: usize) -> [f32; SIZE] {
    let mut one = [0.0; SIZE];
    for k in 0..SIZE {
        one[k] = all[k][lane];
    }
    one
}

#[inline(always)]
fn load<const SIZE: usize>(
    from: &Buffer,
    start: usize,
    step: usize,
) -> ([[f32; LANES]; SIZE], [[f32; LANES]; SIZE]) {
    let (mut re, mut im) = ([[0.0; LANES]; SIZE], [[0.0; LANES]; SIZE]);
    for k in 0..SIZE {
        re[k].copy_from_slice(&from.re[start + k * step..][..LANES]);
        im[k].copy_from_slice(&from.im[start + k * step..][..LANES]);
    }
    (re, im)
}

#[inline(always)]
fn store<const SIZE: usize>(
    to: &mut Buffer,
    start: usize,
    step: usize,
    re: &[[f32; LANES]; SIZE],
    im: &[[f32; LANES]; SIZE],
) {
    for k in 0..SIZE {
        to.re[start + k * step..][..LANES].copy_from_slice(&re[k]);
        to.im[start + k * step..][..LANES].copy_from_slice(&im[k]);
    }
}

#[inline(always)]
fn quarters(all: &[f32]) -> [&[f32]; 4] {
    let len = all.len();
    let (a, rest) = all.split_at(len / 4);
    let (b, rest) = rest.split_at(len / 4);
    let (c, d) = rest.split_at(len / 4);
    [a, b, c, d]
}

#[inline(always)]
fn quarters_mut(all: &mut [f32]) -> [&mut [f32]; 4] {
    let len = all.len();
    let (a, rest) = all.split_at_mut(len / 4);
    let (b, rest) = rest.split_at_mut(len / 4);
    let (c, d) = rest.split_at_mut(len / 4);
    [a, b, c, d]
}

/// The frequencies of something symmetric around 0, in `f64` and slowly.
///
/// `half[i]` is the value at both `i` and `-i`. The result is real and symmetric
/// as well. For building tables at compile time.
pub(crate) const fn symmetric_spectrum(half: &[f64], len: usize) -> [f64; LONGEST] {
    let mut spectrum = [0.0; LONGEST];
    let mut frequency = 0;
    while frequency <= len / 2 {
        // `half[0] + 2 * half[1] * cos(x) + 2 * half[2] * cos(2 * x) + ...`, with
        // Clenshaw's method. It only needs one cosine, which keeps the build fast.
        // https://en.wikipedia.org/wiki/Clenshaw_algorithm
        let twice_cos = 2.0 * cos_pi(2.0 * frequency as f64 / len as f64);
        let (mut last, mut before) = (0.0, 0.0);
        let mut i = half.len() - 1;
        while i > 0 {
            (last, before) = (half[i] + twice_cos * last - before, last);
            i -= 1;
        }
        let sum = half[0] + twice_cos * last - 2.0 * before;
        spectrum[frequency] = sum;
        spectrum[(len - frequency) % len] = sum;
        frequency += 1;
    }
    spectrum
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{boxed::Box, f64::consts::PI, vec::Vec};

    /// Some samples without any pattern.
    fn samples() -> Box<Buffer> {
        let mut buffer = Box::new(Buffer::ZERO);
        for i in 0..LONGEST {
            buffer.re[i] = ((i * i * 7 + i * 13) % 101) as f32 / 101.0 - 0.5;
            buffer.im[i] = ((i * i * 3 + i * 29) % 103) as f32 / 103.0 - 0.5;
        }
        buffer
    }

    fn check(len: usize) {
        let plan = Box::new(Plan::new(len));
        let input = samples();
        let (mut a, mut b) = (input.clone(), Box::new(Buffer::ZERO));
        let [result, scratch] = forward(&plan, &mut a, &mut b);

        let turn: Vec<(f64, f64)> = (0..len)
            .map(|i| (-2.0 * PI * i as f64 / len as f64).sin_cos())
            .collect();
        for frequency in (0..len).step_by(11) {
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

        core::mem::swap(&mut result.re, &mut result.im);
        let [result, _] = inverse(&plan, result, scratch);
        for i in 0..len {
            assert!(
                (result.im[i] / len as f32 - input.re[i]).abs() < 1e-6,
                "{len}: {i}"
            );
            assert!(
                (result.re[i] / len as f32 - input.im[i]).abs() < 1e-6,
                "{len}: {i}"
            );
        }
    }

    #[test]
    fn transforms_match_the_definition_and_undo_each_other() {
        check(16);
        check(32); // 2
        check(48); // 3
        check(64); // 4
        check(80); // 5
        check(112); // 7
        check(256);
        check(1024);
        check(2048);
        check(2352);
        check(2560);
    }

    #[test]
    fn symmetric_spectrum_matches_the_definition() {
        const LEN: usize = 336;
        let half: Vec<f64> = (0..50).map(|i| 1.0 / f64::from(i + 1)).collect();
        let spectrum = symmetric_spectrum(&half, LEN);
        for frequency in (0..LEN).step_by(5) {
            let expected: f64 = (1..50)
                .map(|i| 2.0 * half[i] * (2.0 * PI * (i * frequency) as f64 / LEN as f64).cos())
                .sum();
            assert!((spectrum[frequency] - half[0] - expected).abs() < 1e-11);
        }
    }
}
