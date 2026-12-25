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

    /// The FLAC file that this should become when it's imported, or `None` if its sound
    /// can stay the way it is.
    ///
    /// Only rates that divide evenly are converted. Any other rate stays, so the result
    /// isn't always [in the standard format](Self::is_standard_format).
    #[must_use]
    pub fn conversion(&self) -> Option<Conversion> {
        if !self.codec.is_lossless() {
            return None;
        }
        let conversion = Conversion {
            sample_rate: match self.sample_rate {
                88_200 | 176_400 => 44_100,
                96_000 | 192_000 => 48_000,
                other => other,
            },
            bit_depth: self.bit_depth.map_or(16, |depth| depth.min(16)),
        };
        let is_same = self.codec == Codec::Flac
            && self.bit_depth == Some(conversion.bit_depth)
            && self.sample_rate == conversion.sample_rate;
        (!is_same).then_some(conversion)
    }
}

/// The format of a new FLAC file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Conversion {
    /// Samples per second.
    pub sample_rate: u32,
    /// Bits per sample, at most 16.
    pub bit_depth: u8,
}

impl Conversion {
    /// About how large a file will be that has `size` bytes now. Compressed ones usually
    /// get smaller than this.
    #[must_use]
    pub fn estimate(self, audio: &Audio, size: u64) -> u64 {
        let rates = (
            u64::from(self.sample_rate),
            u64::from(audio.sample_rate.max(1)),
        );
        let depths = (
            u64::from(self.bit_depth),
            u64::from(audio.bit_depth.unwrap_or(self.bit_depth).max(1)),
        );
        size * rates.0 * depths.0 / (rates.1 * depths.1)
    }
}

/// Like `16-bit, 44.1 kHz`.
impl fmt::Display for Conversion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let rate = f64::from(self.sample_rate) / 1000.0;
        write!(f, "{}-bit, {rate} kHz", self.bit_depth)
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

    #[test]
    fn converts_what_isnt_standard() {
        let conversion = |codec, sample_rate, bit_depth| {
            let audio = Audio {
                codec,
                sample_rate,
                bit_depth,
                channels: 2,
                duration: Duration::ZERO,
                md5: None,
                has_picture: false,
                has_stray_id3: false,
            };
            let conversion = audio.conversion()?;
            Some((conversion.sample_rate, conversion.bit_depth))
        };
        for (rate, expected) in [
            (44_100, None),
            (48_000, None),
            (32_000, None),
            (88_200, Some((44_100, 16))),
            (176_400, Some((44_100, 16))),
            (96_000, Some((48_000, 16))),
            (192_000, Some((48_000, 16))),
        ] {
            assert_eq!(conversion(Codec::Flac, rate, Some(16)), expected);
        }
        assert_eq!(
            conversion(Codec::Flac, 44_100, Some(24)),
            Some((44_100, 16))
        );
        assert_eq!(
            conversion(Codec::Flac, 352_800, Some(24)),
            Some((352_800, 16))
        );
        assert_eq!(
            conversion(Codec::Alac, 44_100, Some(16)),
            Some((44_100, 16))
        );
        assert_eq!(conversion(Codec::Pcm, 44_100, Some(8)), Some((44_100, 8)));
        assert_eq!(conversion(Codec::Pcm, 44_100, None), Some((44_100, 16)));
        assert_eq!(conversion(Codec::Mp3, 96_000, None), None);
    }
}
