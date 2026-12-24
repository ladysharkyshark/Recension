//! What we know about one audio file.

use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use crate::tags::Tags;

/// One audio file that could be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Track {
    /// Where it is, relative to the library's folder.
    pub path: PathBuf,
    /// What the file says about its sound.
    pub audio: Audio,
    /// The tags, exactly as found.
    pub tags: Tags,
}

/// The technical side of a track.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Audio {
    /// How the sound is stored.
    pub codec: Codec,
    /// Samples per second.
    pub sample_rate: u32,
    /// Bits per sample. Lossy formats don't have one.
    pub bit_depth: Option<u8>,
    /// 2 for stereo.
    pub channels: u8,
    /// How long it plays.
    pub duration: Duration,
    /// FLAC's checksum of the decoded sound. This is what the file claims, and
    /// nobody has checked it.
    pub md5: Option<[u8; 16]>,
    /// Whether there is a picture inside the file.
    pub has_picture: bool,
    /// Whether a FLAC file also has ID3 tags, which don't belong there.
    pub has_stray_id3: bool,
}

/// How sound is stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[expect(missing_docs, reason = "the names say it")]
pub enum Codec {
    Flac,
    Alac,
    Pcm,
    WavPack,
    MonkeysAudio,
    Dsd,
    Mp3,
    Aac,
    Opus,
    Vorbis,
    Speex,
    Musepack,
}

impl Codec {
    /// Whether the original sound can be recovered exactly.
    #[must_use]
    pub const fn is_lossless(self) -> bool {
        match self {
            Self::Flac
            | Self::Alac
            | Self::Pcm
            | Self::WavPack
            | Self::MonkeysAudio
            | Self::Dsd => true,
            Self::Mp3 | Self::Aac | Self::Opus | Self::Vorbis | Self::Speex | Self::Musepack => {
                false
            }
        }
    }
}

impl Audio {
    /// Whether this is what the library should contain: 16-bit FLAC at 44.1 or
    /// 48 kHz, or any lossy format, because those are never re-encoded.
    #[must_use]
    pub fn is_standard_format(&self) -> bool {
        !self.codec.is_lossless()
            || (self.codec == Codec::Flac
                && self.bit_depth == Some(16)
                && matches!(self.sample_rate, 44_100 | 48_000))
    }
}

/// Like `FLAC, 16-bit, 44.1 kHz, stereo`.
impl fmt::Display for Audio {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.codec)?;
        if let Some(depth) = self.bit_depth {
            write!(f, ", {depth}-bit")?;
        }
        write!(f, ", {} kHz, ", f64::from(self.sample_rate) / 1000.0)?;
        match self.channels {
            1 => f.write_str("mono"),
            2 => f.write_str("stereo"),
            channels => write!(f, "{channels} channels"),
        }
    }
}

impl fmt::Display for Codec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Flac => "FLAC",
            Self::Alac => "ALAC",
            Self::Pcm => "PCM",
            Self::WavPack => "WavPack",
            Self::MonkeysAudio => "Monkey's Audio",
            Self::Dsd => "DSD",
            Self::Mp3 => "MP3",
            Self::Aac => "AAC",
            Self::Opus => "Opus",
            Self::Vorbis => "Vorbis",
            Self::Speex => "Speex",
            Self::Musepack => "Musepack",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describes_the_sound() {
        let mut audio = Audio {
            codec: Codec::Flac,
            sample_rate: 44_100,
            bit_depth: Some(16),
            channels: 2,
            duration: Duration::ZERO,
            md5: None,
            has_picture: false,
            has_stray_id3: false,
        };
        assert_eq!(audio.to_string(), "FLAC, 16-bit, 44.1 kHz, stereo");
        audio.codec = Codec::Opus;
        audio.sample_rate = 48_000;
        audio.bit_depth = None;
        audio.channels = 6;
        assert_eq!(audio.to_string(), "Opus, 48 kHz, 6 channels");
    }
}
