//! Turns lossless songs into Opus or FLAC files, and covers into AVIF files.
//!
//! [`encode`] makes Opus files, in memory:
//!
//! | Step | Module |
//! |---|---|
//! | Decode FLAC, ALAC, WAV or AIFF | [`decode`] |
//! | Mix surround down to stereo | `mix` |
//! | Convert to 48 kHz, which Opus needs | sincope |
//! | Encode, and add tags and a cover | `opus` |
//!
//! [`to_flac`] makes FLAC files. It uses the same decoders, may change the sample rate
//! with sincope and the bit depth with `quantize`, and compares the result.
//!
//! [`picture`] is for covers.
#![deny(unsafe_code)] // Only `flac`, `decode::flac` and `avif` may, to call C libraries.

use recension_core::tags::Tags;
use recension_core::track::Conversion;
use sincope::{Channels, Progress, Resampler, Stage};

#[expect(unsafe_code, reason = "libavif is a C library")]
mod avif;
pub mod decode;
#[expect(unsafe_code, reason = "libFLAC is a C library")]
mod flac;
mod mix;
mod opus;
pub mod picture;
mod quantize;
mod tags;

use decode::{Decode, Format};
use opus::{Encoder, RATE, Unchanged};
use quantize::Quantizer;

/// How many frames to convert at a time.
const FRAMES: usize = 4096;

/// Why a song couldn't be encoded.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The file is damaged or incomplete.
    #[error("the file is damaged: {0}")]
    Damaged(String),
    /// There's something in the file that we can't handle.
    #[error("{0}")]
    Unsupported(String),
    /// sincope doesn't convert this rate to 48 kHz.
    #[error("{0} Hz can't be converted to 48 kHz")]
    SampleRate(u32),
    /// There's no standard for how to mix this many channels.
    #[error("{0} channels can't be mixed down to stereo")]
    Channels(u8),
    /// libopusenc reported a problem.
    #[error("couldn't encode to Opus: {0}")]
    Opus(#[from] opusenc::Error),
    /// libFLAC reported a problem.
    #[error("couldn't encode to FLAC")]
    Flac,
    /// The new file doesn't contain what it should.
    #[error("the new FLAC file sounds different from what was encoded")]
    Mismatch,
    /// The picture is damaged, enormous, or in an unusual format.
    #[error("couldn't read the picture: {0}")]
    Picture(#[from] image::ImageError),
    /// libavif reported a problem.
    #[error("couldn't encode to AVIF: {0}")]
    Avif(String),
}

/// Encodes a song to an Opus file.
///
/// `song` is the whole original file. The Opus file gets the `tags`, not those in
/// `song`, and the picture, which should be a JPEG or PNG file. `bitrate` is what
/// stereo should need on average, in kbit/s.
///
/// A song that is cut off never gives a file, and neither does a FLAC file with
/// damaged sound. The other formats have no checksums, so wrong samples in them go
/// unnoticed.
///
/// # Errors
///
/// If the song is damaged, or its format isn't supported.
pub fn encode(
    song: Vec<u8>,
    tags: &Tags,
    picture: Option<&[u8]>,
    bitrate: u16,
) -> Result<Vec<u8>, Error> {
    let source = decode::open(song)?;
    let encoder = Encoder::new(source.format().channels.min(2), tags, picture, bitrate)?;
    match source.format().sample_rate {
        RATE => convert(source, encoder, &Unchanged),
        44_100 => convert(source, encoder, &Resampler::<44_100, RATE>::new()),
        88_200 => convert(source, encoder, &Resampler::<88_200, RATE>::new()),
        96_000 => convert(source, encoder, &Resampler::<96_000, RATE>::new()),
        176_400 => convert(source, encoder, &Resampler::<176_400, RATE>::new()),
        192_000 => convert(source, encoder, &Resampler::<192_000, RATE>::new()),
        rate => Err(Error::SampleRate(rate)),
    }
}

fn convert(
    source: Box<dyn Decode>,
    encoder: Encoder,
    resampler: &(impl Stage + Clone),
) -> Result<Vec<u8>, Error> {
    if source.format().channels == 1 {
        convert_channels::<1>(source, encoder, resampler)
    } else {
        convert_channels::<2>(source, encoder, resampler)
    }
}

fn convert_channels<const N: usize>(
    mut source: Box<dyn Decode>,
    mut encoder: Encoder,
    resampler: &(impl Stage + Clone),
) -> Result<Vec<u8>, Error> {
    let mixer = mix::Mixer::<N>::new(source.format().channels)?;
    let mut samples = Vec::new();
    resample(
        resampler,
        |frames: &mut Vec<[f32; N]>| {
            let is_more = source.read(&mut samples)?;
            mixer.mix(&samples, frames);
            Ok(is_more)
        },
        |samples| encoder.write(samples),
    )?;
    encoder.finish()
}

/// A stage that isn't on the stack. They have up to 64 KB, and surround needs eight.
#[derive(Clone)]
struct OnHeap<S>(Box<S>);

impl<S: Stage> Stage for OnHeap<S> {
    fn output_len(&self, input: usize) -> usize {
        self.0.output_len(input)
    }

    fn process(&mut self, input: &[f32], output: &mut [f32]) -> Progress {
        self.0.process(input, output)
    }

    fn finish(&mut self, output: &mut [f32]) -> usize {
        self.0.finish(output)
    }

    fn reset(&mut self) {
        self.0.reset();
    }
}

/// Changes the sample rate of everything from `read`, which returns `false` at the end.
fn resample<const N: usize>(
    resampler: &(impl Stage + Clone),
    mut read: impl FnMut(&mut Vec<[f32; N]>) -> Result<bool, Error>,
    mut write: impl FnMut(&[f32]) -> Result<(), Error>,
) -> Result<(), Error> {
    let mut resampler = Channels::<_, N>::new(OnHeap(Box::new(resampler.clone())));
    let mut frames = Vec::new();
    let mut output = vec![[0.0; N]; FRAMES];
    while read(&mut frames)? {
        let mut rest = &frames[..];
        while !rest.is_empty() {
            let progress = resampler.process(rest, &mut output);
            write(output[..progress.written].as_flattened())?;
            rest = &rest[progress.consumed..];
        }
    }
    loop {
        let written = resampler.finish(&mut output);
        if written == 0 {
            return Ok(());
        }
        write(output[..written].as_flattened())?;
    }
}

/// Encodes a lossless song to a FLAC file without tags.
///
/// If the song has the right sample rate already, and all its samples fit into the bit
/// depth, the result sounds exactly the same. Otherwise, it gets dither. The new file is
/// decoded and compared with what went into the encoder.
///
/// # Errors
///
/// If the song is damaged, its format isn't supported, or there is no conversion between
/// the sample rates. It has to be 44.1 kHz from twice or four times that, or 48 kHz from
/// twice or four times that.
pub fn to_flac(song: Vec<u8>, to: Conversion) -> Result<Vec<u8>, Error> {
    let Conversion {
        sample_rate,
        bit_depth,
    } = to;
    let mut source = decode::open(song.clone())?;
    let from = source.format().sample_rate;
    let mut has_dither = true;
    if from == sample_rate {
        has_dither = false;
        let mut samples = Vec::new();
        while source.read(&mut samples)? {
            has_dither |= !quantize::fits(&samples, bit_depth);
        }
    }
    drop(source);

    let source = decode::open(song)?;
    let target = Target {
        to,
        quantizer: Quantizer::new(bit_depth, has_dither),
    };
    match (from, sample_rate) {
        _ if from == sample_rate => target.encode(source, &Unchanged),
        (88_200, 44_100) => target.encode(source, &Resampler::<88_200, 44_100>::new()),
        (176_400, 44_100) => target.encode(source, &Resampler::<176_400, 44_100>::new()),
        (96_000, 48_000) => target.encode(source, &Resampler::<96_000, 48_000>::new()),
        (192_000, 48_000) => target.encode(source, &Resampler::<192_000, 48_000>::new()),
        _ => Err(Error::Unsupported(format!(
            "{from} Hz can't be converted to {sample_rate} Hz"
        ))),
    }
}

struct Target {
    to: Conversion,
    quantizer: Quantizer,
}

impl Target {
    fn encode(
        self,
        source: Box<dyn Decode>,
        resampler: &(impl Stage + Clone),
    ) -> Result<Vec<u8>, Error> {
        match source.format().channels {
            1 => self.encode_channels::<1>(source, resampler),
            2 => self.encode_channels::<2>(source, resampler),
            3 => self.encode_channels::<3>(source, resampler),
            4 => self.encode_channels::<4>(source, resampler),
            5 => self.encode_channels::<5>(source, resampler),
            6 => self.encode_channels::<6>(source, resampler),
            7 => self.encode_channels::<7>(source, resampler),
            8 => self.encode_channels::<8>(source, resampler),
            channels => Err(Error::Unsupported(format!(
                "FLAC can't have {channels} channels"
            ))),
        }
    }

    fn encode_channels<const N: usize>(
        mut self,
        mut source: Box<dyn Decode>,
        resampler: &(impl Stage + Clone),
    ) -> Result<Vec<u8>, Error> {
        let Conversion {
            sample_rate,
            bit_depth,
        } = self.to;
        let channels = source.format().channels;
        let mut encoder = flac::Encoder::new(sample_rate, channels, bit_depth)?;
        let mut samples = Vec::new();
        let mut numbers = Vec::new();
        let mut before = Fingerprint::default();
        resample(
            resampler,
            |frames: &mut Vec<[f32; N]>| {
                let is_more = source.read(&mut samples)?;
                frames.clear();
                frames.extend_from_slice(samples.as_chunks().0);
                Ok(is_more)
            },
            |samples| {
                self.quantizer.quantize(samples, &mut numbers);
                before.add(&numbers);
                encoder.write(&numbers)
            },
        )?;
        let file = encoder.finish()?;

        let mut after = Fingerprint::default();
        let mut result = decode::open(file.clone())?;
        // This is exact for up to 24 bits.
        let mut exact = Quantizer::new(bit_depth, false);
        while result.read(&mut samples)? {
            exact.quantize(&samples, &mut numbers);
            after.add(&numbers);
        }
        let format = Format {
            sample_rate,
            channels,
        };
        if before != after || result.format() != format {
            return Err(Error::Mismatch);
        }
        Ok(file)
    }
}

/// Tells whether two streams of samples are the same without keeping either. Any single
/// difference changes it.
#[derive(Default, PartialEq, Eq)]
struct Fingerprint {
    count: usize,
    hash: u64,
}

impl Fingerprint {
    fn add(&mut self, samples: &[i32]) {
        self.count += samples.len();
        for &sample in samples {
            // From FNV-1a, but with a whole sample at a time.
            self.hash =
                (self.hash ^ u64::from(sample.cast_unsigned())).wrapping_mul(0x100_0000_01b3);
        }
    }
}
