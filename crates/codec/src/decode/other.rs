//! Decodes ALAC, WAV and AIFF with Symphonia.

use std::io::{Cursor, ErrorKind};

use symphonia::core::codecs::audio::AudioDecoder;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatReader, TrackType};
use symphonia::core::io::MediaSourceStream;

use super::{Decode, Format};
use crate::Error;

pub(super) struct Decoder {
    file: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track: u32,
    format: Format,
    /// The first piece, because only that tells us the format for certain.
    first: Vec<f32>,
    /// Frames in the whole file, if it says so.
    total: Option<u64>,
    /// Frames so far.
    decoded: u64,
}

impl Decoder {
    pub(super) fn new(file: Vec<u8>) -> Result<Self, Error> {
        let source = MediaSourceStream::new(Box::new(Cursor::new(file)), Default::default());
        let file = symphonia::default::get_probe()
            .probe(&Hint::new(), source, Default::default(), Default::default())
            .map_err(explain)?;
        let track = file
            .default_track(TrackType::Audio)
            .ok_or_else(|| Error::Unsupported("there's no sound in it".into()))?;
        let parameters = track
            .codec_params
            .as_ref()
            .and_then(|parameters| parameters.audio())
            .ok_or_else(|| Error::Unsupported("there's no sound in it".into()))?;
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(parameters, &Default::default())
            .map_err(explain)?;

        let mut this = Self {
            track: track.id,
            total: track.num_frames,
            file,
            decoder,
            format: Format {
                sample_rate: 0,
                channels: 0,
            },
            first: Vec::new(),
            decoded: 0,
        };
        let mut first = Vec::new();
        if !this.read(&mut first)? {
            return Err(Error::Damaged("there's no sound in it".into()));
        }
        this.first = first;
        Ok(this)
    }
}

impl Decode for Decoder {
    fn format(&self) -> Format {
        self.format
    }

    fn read(&mut self, samples: &mut Vec<f32>) -> Result<bool, Error> {
        samples.clear();
        if !self.first.is_empty() {
            samples.append(&mut self.first);
            return Ok(true);
        }
        let packet = loop {
            match self.file.next_packet() {
                Ok(Some(packet)) if packet.track_id == self.track => break packet,
                Ok(Some(_)) => {}
                Ok(None) if self.total.is_some_and(|total| self.decoded < total) => {
                    return Err(Error::Damaged("some of the sound is missing".into()));
                }
                Ok(None) => return Ok(false),
                Err(error) => return Err(explain(error)),
            }
        };
        let sound = self.decoder.decode(&packet).map_err(explain)?;
        let channels = sound.spec().channels().count();
        let format = Format {
            sample_rate: sound.spec().rate(),
            channels: u8::try_from(channels)
                .map_err(|_| Error::Unsupported("it has too many channels".into()))?,
        };
        if channels == 0 {
            return Err(Error::Damaged("it has no channels".into()));
        }
        if self.format.channels == 0 {
            self.format = format;
        } else if self.format != format {
            return Err(Error::Damaged("the format changes within the file".into()));
        }
        sound.copy_to_vec_interleaved(samples);
        self.decoded += (samples.len() / channels) as u64;
        Ok(true)
    }
}

fn explain(error: SymphoniaError) -> Error {
    match error {
        SymphoniaError::IoError(error) if error.kind() == ErrorKind::UnexpectedEof => {
            Error::Damaged("it ends too early".into())
        }
        SymphoniaError::Unsupported(what) => Error::Unsupported(format!("not supported: {what}")),
        error => Error::Damaged(error.to_string()),
    }
}
