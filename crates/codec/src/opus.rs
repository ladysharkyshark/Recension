//! Writes Opus files with libopusenc.

use opusenc::{Comments, MappingFamily, PictureType};
use recension_core::tags::Tags;
use sincope::{Progress, Stage};

use crate::{Error, tags};

/// Opus always works at this rate.
pub(crate) const RATE: u32 = 48_000;

pub(crate) struct Encoder {
    encoder: opusenc::Encoder,
    file: Vec<u8>,
}

impl Encoder {
    /// Takes one or two channels.
    pub(crate) fn new(
        channels: u8,
        tags: &Tags,
        picture: Option<&[u8]>,
        bitrate: u16,
    ) -> Result<Self, Error> {
        let translated = tags::translate(tags);
        let mut comments = Comments::create();
        for comment in translated.comments {
            comments.add_string(comment)?;
        }
        if let Some(picture) = picture {
            // Never add a description. opusenc 0.3.1 frees it before using it.
            comments.add_picture_from_memory(picture, PictureType::FrontCover, None::<Vec<u8>>)?;
        }

        let mut encoder = opusenc::Encoder::create_pull(
            &comments,
            RATE.cast_signed(),
            channels.into(),
            MappingFamily::MonoStereo,
        )?;
        // One channel needs two thirds as much as two, like in `opusenc`.
        let bitrate = i32::from(bitrate) * 1000 * if channels == 1 { 2 } else { 3 } / 3;
        encoder.set_bitrate(bitrate)?;
        encoder.set_vbr_enabled(true)?;
        encoder.set_vbr_constraint(false)?;
        encoder.set_header_gain(translated.gain.into())?;
        Ok(Self {
            encoder,
            file: Vec::new(),
        })
    }

    /// Adds samples. With two channels, they take turns.
    pub(crate) fn write(&mut self, samples: &[f32]) -> Result<(), Error> {
        self.encoder.write_float(samples)?;
        self.collect(false);
        Ok(())
    }

    /// The finished file.
    pub(crate) fn finish(mut self) -> Result<Vec<u8>, Error> {
        self.encoder.drain()?;
        self.collect(true);
        Ok(self.file)
    }

    fn collect(&mut self, everything: bool) {
        while let Some(page) = self.encoder.get_page(everything) {
            self.file.extend_from_slice(page);
        }
    }
}

/// Takes the place of a resampler if the rate is already right.
#[derive(Clone)]
pub(crate) struct Unchanged;

impl Stage for Unchanged {
    fn output_len(&self, input: usize) -> usize {
        input
    }

    fn process(&mut self, input: &[f32], output: &mut [f32]) -> Progress {
        let count = input.len().min(output.len());
        output[..count].copy_from_slice(&input[..count]);
        Progress {
            consumed: count,
            written: count,
        }
    }

    fn finish(&mut self, _: &mut [f32]) -> usize {
        0
    }

    fn reset(&mut self) {}
}
