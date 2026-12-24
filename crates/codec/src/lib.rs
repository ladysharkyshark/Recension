//! Turns lossless songs into Opus files, and covers into AVIF files.
//!
//! [`encode`] does all of it for songs, in memory:
//!
//! | Step | Module |
//! |---|---|
//! | Decode FLAC, ALAC, WAV or AIFF | [`decode`] |
//! | Mix surround down to stereo | `mix` |
//! | Convert to 48 kHz, which Opus needs | sincope |
//! | Encode, and add tags and a cover | `opus` |
//!
//! [`picture`] is for covers.
#![deny(unsafe_code)] // Only `decode::flac` and `avif` may, to call C libraries.

use recension_core::tags::Tags;
use sincope::{Channels, Resampler, Stage};

#[expect(unsafe_code, reason = "libavif is a C library")]
mod avif;
pub mod decode;
mod mix;
mod opus;
pub mod picture;
mod tags;

use decode::Decode;
use opus::{Encoder, RATE, Unchanged};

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
    let mut resampler = Channels::<_, N>::new(resampler.clone());
    let mut samples = Vec::new();
    let mut frames = Vec::new();
    let mut output = vec![[0.0; N]; FRAMES];

    while source.read(&mut samples)? {
        mixer.mix(&samples, &mut frames);
        let mut rest = &frames[..];
        while !rest.is_empty() {
            let progress = resampler.process(rest, &mut output);
            encoder.write(output[..progress.written].as_flattened())?;
            rest = &rest[progress.consumed..];
        }
    }
    loop {
        let written = resampler.finish(&mut output);
        if written == 0 {
            return encoder.finish();
        }
        encoder.write(output[..written].as_flattened())?;
    }
}
