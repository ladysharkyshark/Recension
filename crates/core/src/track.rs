//! What we know about one audio file.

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
