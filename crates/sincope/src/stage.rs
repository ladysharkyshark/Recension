//! Samples flowing through one filter.
//!
//! Audio arrives in chunks, and the filter needs samples from both sides of
//! each output. Near the start of a chunk, some of those are in the previous
//! one, so a stage remembers the last few samples it saw.
//!
//! <div>
#![doc = include_str!("../docs/figures/chunks.svg")]
//! </div>

use crate::{
    fft,
    kernel::{self, HALVE_LANES, LANES},
    table::{HalfBand, Spectrum, Table},
};

/// How far a call to [`Stage::process`] got.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[must_use = "input that wasn't consumed has to be passed in again"]
pub struct Progress {
    /// Input samples that were used. Continue after them next time.
    pub consumed: usize,
    /// Output samples that were written.
    pub written: usize,
}

/// Something that turns samples at one rate into samples at another.
///
/// A stage handles one channel. For stereo, use two.
pub trait Stage {
    /// The exact number of output samples for a whole stream of `input` samples.
    fn output_len(&self, input: usize) -> usize;

    /// Convert as much as possible.
    ///
    /// Stops when `input` runs out or `output` is full, whichever is first. It
    /// lags behind slightly, because it needs samples from after each output.
    /// [`finish`](Self::finish) returns the ones that are still missing.
    fn process(&mut self, input: &[f32], output: &mut [f32]) -> Progress;

    /// Write what is left at the end of a stream, as if silence followed.
    ///
    /// Returns the number of samples written. Call it until it returns 0. After
    /// that, the stage is ready for the next stream.
    fn finish(&mut self, output: &mut [f32]) -> usize;

    /// Forget everything, ready for a new stream.
    fn reset(&mut self);
}

/// Converts by any ratio: every `DOWN` input samples become `UP` output samples.
///
/// From 44.1 to 48 kHz, `UP` is 160 and `DOWN` is 147.
#[derive(Clone, Debug)]
pub struct Polyphase<const UP: usize, const DOWN: usize, const TAPS: usize> {
    table: &'static Table<UP, TAPS>,
    /// The last samples of the input so far, oldest first.
    history: [f32; TAPS],
    /// Where the next output is.
    next: Position,
    count: Count<UP, DOWN>,
}

/// The input samples and the row that make up one output sample.
#[derive(Clone, Copy, Debug)]
struct Position {
    /// The first input sample, counted from the start of the next chunk.
    /// Negative means that it is in the history.
    start: isize,
    /// The row of the table. In other words, how far the output is past an input
    /// sample, in steps of `1 / UP`.
    row: usize,
}

impl<const UP: usize, const DOWN: usize, const TAPS: usize> Polyphase<UP, DOWN, TAPS> {
    const START: Position = Position {
        // The first output is exactly at the first input sample.
        start: -(Table::<UP, TAPS>::BEFORE as isize),
        row: 0,
    };

    /// Start a new stream.
    #[must_use]
    pub const fn new(table: &'static Table<UP, TAPS>) -> Self {
        const {
            assert!(DOWN > 0, "DOWN must not be 0");
            assert!(gcd(UP, DOWN) == 1, "UP / DOWN must be in lowest terms");
        }

        Self {
            table,
            history: [0.0; TAPS],
            next: Self::START,
            count: Count::new(),
        }
    }

    /// Move on by `count` outputs. Each is `DOWN / UP` input samples further.
    ///
    /// These are whole numbers, so nothing is ever rounded and the position
    /// can't drift, however long the stream is.
    const fn advance(&mut self, count: usize) {
        let row = self.next.row + count * DOWN;
        self.next.start += (row / UP) as isize;
        self.next.row = row % UP;
    }

    /// Compute outputs one at a time, and return how many.
    ///
    /// Continues for as long as they start before `end`. The first sample in
    /// `samples` is at `first`. Both are counted like [`Position::start`].
    fn singles(&mut self, samples: &[f32], first: isize, end: isize, output: &mut [f32]) -> usize {
        let Ok(room @ 1..) = usize::try_from(end - self.next.start) else {
            return 0;
        };
        let ready = (room as u64 * UP as u64 - self.next.row as u64).div_ceil(DOWN as u64);
        let len = usize::try_from(ready).map_or(output.len(), |ready| ready.min(output.len()));
        if len == 0 {
            // The next output may start after the end of `samples`.
            return 0;
        }

        let samples = &samples[(self.next.start - first).unsigned_abs()..];
        kernel::singles::<UP, DOWN, TAPS>(self.table, self.next.row, samples, &mut output[..len]);
        self.advance(len);
        len
    }

    /// Compute the outputs that need samples from the history.
    fn join(&mut self, input: &[f32], end: isize, output: &mut [f32]) -> usize {
        if self.next.start >= end.min(0) {
            return 0;
        }
        // Put the start of the input behind the history.
        let mut joined = [self.history, [0.0; TAPS]];
        let len = input.len().min(TAPS);
        joined[1][..len].copy_from_slice(&input[..len]);
        self.singles(joined.as_flattened(), -(TAPS as isize), end.min(0), output)
    }

    /// Compute as many outputs as possible in blocks, and return how many.
    ///
    /// After a whole block, the row is the same as before it.
    fn blocks(&mut self, input: &[f32], output: &mut [f32]) -> usize {
        let len = LANES * UP;
        let mut written = 0;
        for block in output.chunks_exact_mut(len) {
            let Ok(start) = usize::try_from(self.next.start) else {
                break; // Some samples are still in the history.
            };
            let last = start + (self.next.row + (len - 1) * DOWN) / UP;
            if last + TAPS > input.len() {
                break;
            }
            kernel::block::<UP, DOWN, TAPS>(self.table, self.next.row, &input[start..], block);
            self.advance(len);
            written += len;
        }
        written
    }

    /// Like [`Stage::process`], without counting the samples.
    fn run(&mut self, input: &[f32], output: &mut [f32]) -> Progress {
        // Outputs that start before this have all of their samples.
        let end = input.len() as isize - TAPS as isize + 1;

        let mut written = self.join(input, end, output);
        written += self.blocks(input, &mut output[written..]);
        written += self.singles(input, 0, end, &mut output[written..]);

        let consumed = if self.next.start < end {
            // The output is full. Keep what the next one needs.
            self.next.start.max(0).unsigned_abs()
        } else {
            input.len()
        };
        self.remember(&input[..consumed]);

        Progress { consumed, written }
    }

    /// Add the end of `input` to the history.
    fn remember(&mut self, input: &[f32]) {
        if let Some(end) = input.last_chunk::<TAPS>() {
            self.history = *end;
        } else {
            self.history.copy_within(input.len().., 0);
            self.history[TAPS - input.len()..].copy_from_slice(input);
        }
        self.next.start -= input.len() as isize;
    }
}

impl<const UP: usize, const DOWN: usize, const TAPS: usize> Stage for Polyphase<UP, DOWN, TAPS> {
    fn output_len(&self, input: usize) -> usize {
        Count::<UP, DOWN>::output_len(input)
    }

    fn process(&mut self, input: &[f32], output: &mut [f32]) -> Progress {
        let progress = self.run(input, output);
        self.count.add(progress);
        progress
    }

    fn finish(&mut self, output: &mut [f32]) -> usize {
        let missing = self.count.missing();
        let len = flush(self, Self::run, missing, output);
        self.count.written += len as u64;
        if missing == len as u64 {
            self.reset();
        }
        len
    }

    fn reset(&mut self) {
        *self = Self::new(self.table);
    }
}

/// Samples that [`Halve`] can hold on to, in each of its two buffers.
const BUFFER: usize = 1024;

/// Halves the sample rate, much faster than [`Polyphase`] could.
///
/// Every output is at an even input sample. Of the samples around it, only the
/// odd ones have a weight that isn't zero. So this splits its input into even
/// and odd samples first. After that, everything it needs is next to each other.
///
/// It computes 64 outputs at a time, even if it only needs one. So very small
/// chunks work, but aren't fast.
#[derive(Clone, Debug)]
pub struct Halve<const PAIRS: usize> {
    filter: &'static HalfBand<PAIRS>,
    even: [f32; BUFFER],
    odd: [f32; BUFFER],
    /// How many samples are in each buffer.
    evens: usize,
    odds: usize,
    /// The next output. Its centre is `even[next]`, and its first odd sample is
    /// `odd[next]`.
    next: usize,
    count: Count<1, 2>,
}

impl<const PAIRS: usize> Halve<PAIRS> {
    /// Fill the buffers up to here. What comes after is room for the kernel,
    /// which always reads enough for 64 outputs.
    const FULL: usize = BUFFER - HALVE_LANES;

    /// Start a new stream.
    #[must_use]
    pub const fn new(filter: &'static HalfBand<PAIRS>) -> Self {
        const {
            assert!(4 * PAIRS <= Self::FULL, "the filter is too long");
        }

        Self {
            filter,
            even: [0.0; BUFFER],
            odd: [0.0; BUFFER],
            evens: 0,
            // Silence before the first sample.
            odds: PAIRS,
            next: 0,
            count: Count::new(),
        }
    }

    /// Like [`Stage::process`], without counting the samples.
    fn run(&mut self, input: &[f32], output: &mut [f32]) -> Progress {
        let mut progress = Progress::default();
        loop {
            // Take no more input than the output has room for.
            let room = output.len() - progress.written;
            let taken = self.take(&input[progress.consumed..], room);
            let written = self.compute(&mut output[progress.written..]);
            progress.consumed += taken;
            progress.written += written;
            if taken == 0 && written == 0 {
                return progress;
            }
        }
    }

    /// Move input into the buffers, at most as much as `outputs` outputs need.
    /// Returns the number of samples taken.
    fn take(&mut self, input: &[f32], outputs: usize) -> usize {
        // Always make space if there is input left, so there is progress.
        if self.odds >= Self::FULL || self.evens >= Self::FULL {
            self.even.copy_within(self.next..self.evens, 0);
            self.odd.copy_within(self.next..self.odds, 0);
            self.evens -= self.next;
            self.odds -= self.next;
            self.next = 0;
        }

        // The last output needs the odd samples up to here.
        let end = outputs.saturating_add(self.next + 2 * PAIRS - 1);
        let mut input = input;
        let len = input.len();

        // In the stream, even and odd samples take turns, starting with even.
        let odd_is_next = self.evens + PAIRS > self.odds;
        if odd_is_next
            && self.odds < end.min(Self::FULL)
            && let Some((&first, rest)) = input.split_first()
        {
            self.odd[self.odds] = first;
            self.odds += 1;
            input = rest;
        } else if odd_is_next {
            return 0;
        }

        let space = end.min(Self::FULL).saturating_sub(self.odds);
        let (pairs, rest) = input.as_chunks::<2>();
        let count = pairs.len().min(space);
        let even = &mut self.even[self.evens..][..count];
        let odd = &mut self.odd[self.odds..][..count];
        for ((even, odd), pair) in even.iter_mut().zip(odd).zip(pairs) {
            [*even, *odd] = *pair;
        }
        self.evens += count;
        self.odds += count;

        let mut taken = len - input.len() + 2 * count;
        if count == pairs.len()
            && count < space
            && let [last] = rest
        {
            self.even[self.evens] = *last;
            self.evens += 1;
            taken += 1;
        }
        taken
    }

    /// Compute the outputs that have all of their samples.
    fn compute(&mut self, output: &mut [f32]) -> usize {
        let ready = (self.odds + 1).saturating_sub(self.next + 2 * PAIRS);
        let len = ready.min(output.len());

        for block in output[..len].chunks_mut(HALVE_LANES) {
            let mut lanes = [0.0; HALVE_LANES];
            let even = samples_at(&self.even, self.next);
            let odd = &self.odd[self.next..];
            if let Ok(block) = <&mut [f32; HALVE_LANES]>::try_from(&mut *block) {
                kernel::halve(self.filter, even, odd, block);
            } else {
                // The rest of the lanes are made of old samples. Drop them.
                kernel::halve(self.filter, even, odd, &mut lanes);
                block.copy_from_slice(&lanes[..block.len()]);
            }
            self.next += block.len();
        }
        len
    }
}

impl<const PAIRS: usize> Stage for Halve<PAIRS> {
    fn output_len(&self, input: usize) -> usize {
        Count::<1, 2>::output_len(input)
    }

    fn process(&mut self, input: &[f32], output: &mut [f32]) -> Progress {
        let progress = self.run(input, output);
        self.count.add(progress);
        progress
    }

    fn finish(&mut self, output: &mut [f32]) -> usize {
        let missing = self.count.missing();
        let len = flush(self, Self::run, missing, output);
        self.count.written += len as u64;
        if missing == len as u64 {
            self.reset();
        }
        len
    }

    fn reset(&mut self) {
        *self = Self::new(self.filter);
    }
}

/// Samples that [`Spectral`] converts at a time, at the higher rate.
const PAIR: usize = 2 * fft::LONGEST;

/// Doubles or halves the sample rate with a very steep filter.
///
/// It converts blocks of audio to frequencies, applies the filter there, and
/// converts them back. Unlike with the other stages, a longer filter hardly takes
/// more time.
///
/// <div>
#[doc = include_str!("../docs/figures/blocks.svg")]
/// </div>
///
/// It works on two blocks of up to 2560 samples at a time, so the output lags
/// further behind than with the others, and it needs about 40 KB of stack space.
#[derive(Clone, Debug)]
pub struct Spectral<const UP: usize, const DOWN: usize> {
    spectrum: &'static Spectrum<UP, DOWN>,
    /// The next two blocks, and how much of them is there.
    input: [f32; PAIR],
    filled: usize,
    /// Finished samples that haven't been written.
    output: [f32; PAIR],
    start: usize,
    end: usize,
    count: Count<UP, DOWN>,
}

impl<const UP: usize, const DOWN: usize> Spectral<UP, DOWN> {
    /// Start a new stream.
    #[must_use]
    pub const fn new(spectrum: &'static Spectrum<UP, DOWN>) -> Self {
        Self {
            spectrum,
            input: [0.0; PAIR],
            // Silence before the first sample.
            filled: spectrum.overlap,
            output: [0.0; PAIR],
            start: 0,
            end: 0,
            count: Count::new(),
        }
    }

    /// Like [`Stage::process`], without counting the samples.
    fn run(&mut self, input: &[f32], output: &mut [f32]) -> Progress {
        let step = self.spectrum.step();
        let full = Spectrum::<UP, DOWN>::INPUT + step;
        let mut progress = Progress::default();
        loop {
            let ready = &self.output[self.start..self.end];
            let output = &mut output[progress.written..];
            let len = ready.len().min(output.len());
            output[..len].copy_from_slice(&ready[..len]);
            self.start += len;
            progress.written += len;
            if self.start < self.end {
                return progress; // The output is full.
            }

            let input = &input[progress.consumed..];
            let len = input.len().min(full - self.filled);
            self.input[self.filled..][..len].copy_from_slice(&input[..len]);
            self.filled += len;
            progress.consumed += len;
            if self.filled < full {
                return progress;
            }

            (self.start, self.end) = (0, 2 * (step / DOWN * UP));
            kernel::spectral::<UP, DOWN>(
                self.spectrum,
                &self.input[..full],
                &mut self.output[..self.end],
            );
            self.input.copy_within(2 * step..full, 0);
            self.filled = full - 2 * step;
        }
    }
}

impl<const UP: usize, const DOWN: usize> Stage for Spectral<UP, DOWN> {
    fn output_len(&self, input: usize) -> usize {
        Count::<UP, DOWN>::output_len(input)
    }

    fn process(&mut self, input: &[f32], output: &mut [f32]) -> Progress {
        let progress = self.run(input, output);
        self.count.add(progress);
        progress
    }

    fn finish(&mut self, output: &mut [f32]) -> usize {
        let missing = self.count.missing();
        let len = flush(self, Self::run, missing, output);
        self.count.written += len as u64;
        if missing == len as u64 {
            self.reset();
        }
        len
    }

    fn reset(&mut self) {
        *self = Self::new(self.spectrum);
    }
}

/// Samples that [`Chain`] can hold on to between its stages.
const BETWEEN: usize = 4096;

/// Two stages in a row.
#[derive(Clone, Debug)]
pub struct Chain<A, B> {
    first: A,
    second: B,
    /// What `first` has written and `second` hasn't read.
    between: [f32; BETWEEN],
    start: usize,
    end: usize,
    /// Whether [`finish`](Stage::finish) was called.
    finishing: bool,
}

impl<A: Stage, B: Stage> Chain<A, B> {
    /// Pass everything through `first`, and then through `second`.
    #[must_use]
    pub const fn new(first: A, second: B) -> Self {
        Self {
            first,
            second,
            between: [0.0; BETWEEN],
            start: 0,
            end: 0,
            finishing: false,
        }
    }

    /// Pass what is in between to the second stage, and return how much it wrote.
    fn drain(&mut self, output: &mut [f32]) -> usize {
        let progress = self
            .second
            .process(&self.between[self.start..self.end], output);
        self.start += progress.consumed;
        progress.written
    }
}

impl<A: Stage, B: Stage> Stage for Chain<A, B> {
    fn output_len(&self, input: usize) -> usize {
        self.second.output_len(self.first.output_len(input))
    }

    fn process(&mut self, input: &[f32], output: &mut [f32]) -> Progress {
        self.finishing = false;
        let mut progress = Progress::default();
        loop {
            progress.written += self.drain(&mut output[progress.written..]);
            if self.start < self.end {
                return progress; // The output is full.
            }

            let first = self
                .first
                .process(&input[progress.consumed..], &mut self.between);
            progress.consumed += first.consumed;
            (self.start, self.end) = (0, first.written);
            if first.written == 0 {
                return progress;
            }
        }
    }

    fn finish(&mut self, output: &mut [f32]) -> usize {
        let mut written = 0;
        while !self.finishing {
            written += self.drain(&mut output[written..]);
            if self.start < self.end {
                return written;
            }
            (self.start, self.end) = (0, self.first.finish(&mut self.between));
            self.finishing = self.end == 0;
        }

        written += self.second.finish(&mut output[written..]);
        if written < output.len() {
            self.reset();
        }
        written
    }

    fn reset(&mut self) {
        self.first.reset();
        self.second.reset();
        (self.start, self.end) = (0, 0);
        self.finishing = false;
    }
}

/// Pass silence through `run` until the `missing` samples are out, or until
/// `output` is full. Returns the number of samples written.
fn flush<S>(
    stage: &mut S,
    run: impl Fn(&mut S, &[f32], &mut [f32]) -> Progress,
    missing: u64,
    output: &mut [f32],
) -> usize {
    let len = usize::try_from(missing).map_or(output.len(), |missing| missing.min(output.len()));
    let mut written = 0;
    while written < len {
        written += run(stage, &[0.0; 256], &mut output[written..len]).written;
    }
    len
}

/// Counts samples, to know how many are still missing at the end.
#[derive(Clone, Copy, Debug)]
struct Count<const UP: usize, const DOWN: usize> {
    received: u64,
    written: u64,
}

impl<const UP: usize, const DOWN: usize> Count<UP, DOWN> {
    const fn new() -> Self {
        Self {
            received: 0,
            written: 0,
        }
    }

    /// Going through `u128`, because `input * UP` could overflow.
    const fn output_len(input: usize) -> usize {
        (input as u128 * UP as u128).div_ceil(DOWN as u128) as usize
    }

    const fn add(&mut self, progress: Progress) {
        self.received += progress.consumed as u64;
        self.written += progress.written as u64;
    }

    /// Outputs that belong to the samples received, but aren't written yet.
    const fn missing(&self) -> u64 {
        let total = (self.received as u128 * UP as u128).div_ceil(DOWN as u128);
        (total - self.written as u128) as u64
    }
}

/// The `N` samples from `start` on.
fn samples_at<const N: usize>(samples: &[f32], start: usize) -> &[f32; N] {
    samples[start..]
        .first_chunk()
        .expect("the caller checks that they are there")
}

/// The largest number that divides both.
const fn gcd(a: usize, b: usize) -> usize {
    if b == 0 { a } else { gcd(b, a % b) }
}
