//! Stereo and more.

use crate::stage::{Progress, Stage};
use core::array;

/// Samples to separate at a time.
const BUFFER: usize = 4096;

/// Converts `N` channels at once, for example with a [`Resampler`](crate::Resampler).
///
/// It works with frames, which have one sample for each channel. This is also
/// called interleaved audio, and is what most decoders and encoders use:
///
/// ```
/// use sincope::{Channels, Resampler};
///
/// let mut resampler = Channels::<_, 2>::new(Resampler::<44_100, 48_000>::new());
///
/// // Left, right, left, right, ...
/// let samples = [0.0; 882];
/// let (frames, _) = samples.as_chunks::<2>();
///
/// let mut output = vec![[0.0; 2]; resampler.output_len(frames.len())];
/// let progress = resampler.process(frames, &mut output);
/// resampler.finish(&mut output[progress.written..]);
///
/// // Back to single samples.
/// assert_eq!(output.as_flattened().len(), 960);
/// ```
///
/// All lengths are in frames. It needs about 32 KB of stack space.
///
/// If your channels are already separate, use one [`Stage`] for each. That skips
/// some copying.
#[derive(Clone, Debug)]
pub struct Channels<S, const N: usize> {
    stages: [S; N],
}

impl<S: Stage, const N: usize> Channels<S, N> {
    /// Use copies of `stage`, which should be new.
    #[must_use]
    pub fn new(stage: S) -> Self
    where
        S: Clone,
    {
        const {
            assert!(N > 0, "there must be at least one channel");
        }
        Self {
            stages: array::from_fn(|_| stage.clone()),
        }
    }

    /// The exact number of output frames for a whole stream of `input` frames.
    #[must_use]
    pub fn output_len(&self, input: usize) -> usize {
        self.stages[0].output_len(input)
    }

    /// Convert as much as possible.
    ///
    /// Stops when `input` runs out or `output` is full, whichever is first.
    pub fn process(&mut self, input: &[[f32; N]], output: &mut [[f32; N]]) -> Progress {
        let mut separate = [0.0; BUFFER];
        let mut converted = [0.0; BUFFER];
        let mut total = Progress::default();

        loop {
            let input = &input[total.consumed..];
            let output = &mut output[total.written..];
            let input = &input[..input.len().min(BUFFER)];
            let room = output.len().min(BUFFER);

            // Every channel is at the same position, so they all get equally far.
            let mut progress = Progress::default();
            for (channel, stage) in self.stages.iter_mut().enumerate() {
                for (sample, frame) in separate.iter_mut().zip(input) {
                    *sample = frame[channel];
                }
                progress = stage.process(&separate[..input.len()], &mut converted[..room]);
                for (frame, sample) in output.iter_mut().zip(&converted[..progress.written]) {
                    frame[channel] = *sample;
                }
            }

            if progress == Progress::default() {
                return total;
            }
            total.consumed += progress.consumed;
            total.written += progress.written;
        }
    }

    /// Write what is left at the end of a stream, as if silence followed.
    ///
    /// Returns the number of frames written. Call it until it returns 0. After
    /// that, it is ready for the next stream.
    pub fn finish(&mut self, output: &mut [[f32; N]]) -> usize {
        let mut converted = [0.0; BUFFER];
        let room = output.len().min(BUFFER);
        let mut written = 0;
        for (channel, stage) in self.stages.iter_mut().enumerate() {
            written = stage.finish(&mut converted[..room]);
            for (frame, sample) in output.iter_mut().zip(&converted[..written]) {
                frame[channel] = *sample;
            }
        }
        written
    }

    /// Forget everything, ready for a new stream.
    pub fn reset(&mut self) {
        self.stages.iter_mut().for_each(Stage::reset);
    }
}
