//! Samples flowing through one filter.
//!
//! Audio arrives in chunks, and the filter needs samples from both sides of
//! each output. Near the start of a chunk, some of those are in the previous
//! one, so a stage remembers the last few samples it saw.
//!
//! <div>
#![doc = include_str!("../docs/figures/chunks.svg")]
//! </div>

use crate::table::Table;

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
    /// Samples received and written since the start of the stream.
    received: u64,
    written: u64,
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
            received: 0,
            written: 0,
        }
    }

    /// Move on to the next output. It is `DOWN / UP` input samples further.
    ///
    /// These are whole numbers, so nothing is ever rounded and the position
    /// can't drift, however long the stream is.
    const fn advance(&mut self) {
        let row = self.next.row + DOWN;
        self.next.start += (row / UP) as isize;
        self.next.row = row % UP;
    }

    /// Compute the next output. All of its samples must be in the history or in
    /// `input`.
    fn compute(&self, input: &[f32]) -> f32 {
        let row = self.table.row(self.next.row);

        if let Ok(start) = usize::try_from(self.next.start) {
            return dot(&input[start..start + TAPS], row);
        }

        // Some samples are still in the history. Put them in front of the rest.
        let old = self.next.start.unsigned_abs();
        let mut joined = [0.0; TAPS];
        joined[..old].copy_from_slice(&self.history[TAPS - old..]);
        joined[old..].copy_from_slice(&input[..TAPS - old]);
        dot(&joined, row)
    }

    /// Whether all samples for the next output are there, given `len` new ones.
    const fn is_ready(&self, len: usize) -> bool {
        self.next.start + TAPS as isize <= len as isize
    }

    /// Like [`Stage::process`], without counting the samples.
    fn run(&mut self, input: &[f32], output: &mut [f32]) -> Progress {
        let mut written = 0;
        while written < output.len() && self.is_ready(input.len()) {
            output[written] = self.compute(input);
            written += 1;
            self.advance();
        }

        let consumed = if self.is_ready(input.len()) {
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
        // Going through u128 because `input * UP` could overflow.
        (input as u128 * UP as u128).div_ceil(DOWN as u128) as usize
    }

    fn process(&mut self, input: &[f32], output: &mut [f32]) -> Progress {
        let progress = self.run(input, output);
        self.received += progress.consumed as u64;
        self.written += progress.written as u64;
        progress
    }

    fn finish(&mut self, output: &mut [f32]) -> usize {
        let total = (u128::from(self.received) * UP as u128).div_ceil(DOWN as u128);
        let missing = total - u128::from(self.written);
        let len = usize::try_from(missing).map_or(output.len(), |m| m.min(output.len()));

        let mut done = 0;
        while done < len {
            done += self.run(&[0.0; TAPS], &mut output[done..len]).written;
        }

        self.written += len as u64;
        if missing == len as u128 {
            self.reset();
        }
        len
    }

    fn reset(&mut self) {
        *self = Self::new(self.table);
    }
}

/// Multiply each sample with its weight and add everything up.
///
/// The algebraic operations allow the compiler to add in a different order,
/// which it needs to do several at once.
fn dot(samples: &[f32], weights: &[f32]) -> f32 {
    samples
        .iter()
        .zip(weights)
        .fold(0.0, |sum: f32, (&sample, &weight)| {
            sum.algebraic_add(sample.algebraic_mul(weight))
        })
}

/// The largest number that divides both.
const fn gcd(a: usize, b: usize) -> usize {
    if b == 0 { a } else { gcd(b, a % b) }
}
