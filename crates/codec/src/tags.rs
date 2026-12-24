//! Prepares tags for Opus files.
//!
//! They are the same as in FLAC files, except for loudness. Instead of
//! `ReplayGain`, Opus has a gain that every player has to apply, and tags that add
//! to it. See [RFC 7845, section 5][rfc].
//!
//! [rfc]: https://www.rfc-editor.org/rfc/rfc7845#section-5

use recension_core::tags::{Entry, Tags};

/// How loud `ReplayGain` makes music by default, in LUFS. Its 89 dB count from a
/// different zero.
const REPLAY_GAIN: f64 = -18.0;

/// How loud Opus files should be, in LUFS.
const OPUS: f64 = -23.0;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Translated {
    /// Like `TITLE=Hunter`. They have no zero bytes.
    pub comments: Vec<String>,
    /// What players always apply, in 256ths of a dB.
    pub gain: i16,
}

/// Leaves out whatever can't be in an Opus file.
pub(crate) fn translate(tags: &Tags) -> Translated {
    let mut comments = Vec::new();
    let mut album = None;
    let mut track = None;
    let mut target = REPLAY_GAIN;
    for entry in tags.entries() {
        let Entry::Field { name, value } = entry else {
            continue;
        };
        match name.to_ascii_uppercase().as_str() {
            "REPLAYGAIN_ALBUM_GAIN" => album = decibels(value).or(album),
            "REPLAYGAIN_TRACK_GAIN" => track = decibels(value).or(track),
            "REPLAYGAIN_REFERENCE_LOUDNESS" => {
                if let Some(value) = decibels(value) {
                    // Some programs write LUFS, which are negative.
                    target = if value < 0.0 {
                        value
                    } else {
                        value - 89.0 + REPLAY_GAIN
                    };
                }
            }
            // The peaks are different after encoding. The rest are pictures, which
            // we add ourselves, and a list of channels, which we may have mixed.
            "REPLAYGAIN_ALBUM_PEAK"
            | "REPLAYGAIN_TRACK_PEAK"
            | "METADATA_BLOCK_PICTURE"
            | "COVERART"
            | "COVERARTMIME"
            | "WAVEFORMATEXTENSIBLE_CHANNEL_MASK" => {}
            _ if is_valid_name(name) => {
                comments.push(format!("{name}={}", value.replace('\0', "")));
            }
            _ => {}
        }
    }

    // Always applying the gain for the album keeps its songs in balance.
    let offset = OPUS - target;
    if let Some(track) = track {
        // Opus has its own tag for this, and there must not be two.
        comments.retain(|comment| {
            let name = comment.split('=').next().unwrap_or_default();
            !name.eq_ignore_ascii_case("R128_TRACK_GAIN")
        });
        let gain = track - album.unwrap_or(-offset);
        comments.push(format!("R128_TRACK_GAIN={}", fixed(gain)));
    }
    Translated {
        comments,
        gain: album.map_or(0, |album| fixed(album + offset)),
    }
}

/// Reads something like `-7.25 dB`.
fn decibels(text: &str) -> Option<f64> {
    let number = text.split_whitespace().next()?;
    let number = number.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    number.parse().ok().filter(|gain: &f64| gain.is_finite())
}

/// Rounds to 256ths of a dB.
#[expect(clippy::cast_possible_truncation, reason = "it stops at the limits")]
fn fixed(gain: f64) -> i16 {
    (gain * 256.0).round() as i16
}

fn is_valid_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| matches!(b, 0x20..=0x7d) && b != b'=')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn translate(fields: &[(&str, &str)]) -> Translated {
        let mut tags = Tags::default();
        for &(name, value) in fields {
            tags.push(name, value);
        }
        super::translate(&tags)
    }

    fn translated(comments: &[&str], gain: i16) -> Translated {
        let comments = comments.iter().map(ToString::to_string).collect();
        Translated { comments, gain }
    }

    #[test]
    fn keeps_tags_and_their_order() {
        assert_eq!(
            translate(&[("TITLE", "täst"), ("artist", "a=b"), ("artist", "")]),
            translated(&["TITLE=täst", "artist=a=b", "artist="], 0)
        );
    }

    #[test]
    fn leaves_out_what_does_not_fit() {
        let mut tags = Tags::from_iter([Entry::Malformed(b"garbage".to_vec())]);
        for name in ["", "a=b", "tïtle", "Metadata_Block_Picture"] {
            tags.push(name, "x");
        }
        tags.push("TITLE", "a\0b");
        assert_eq!(super::translate(&tags), translated(&["TITLE=ab"], 0));
    }

    /// The numbers are what `opusenc` 0.2 writes for the same tags.
    #[test]
    fn turns_replay_gain_into_opus_gain() {
        let album = ("REPLAYGAIN_ALBUM_GAIN", "-8.00 dB");
        let track = ("replaygain_track_gain", "-7.00 dB");
        let peak = ("REPLAYGAIN_TRACK_PEAK", "0.98");
        assert_eq!(
            translate(&[album, track, peak]),
            translated(&["R128_TRACK_GAIN=256"], -13 * 256)
        );
        assert_eq!(translate(&[album]), translated(&[], -13 * 256));
    }

    /// `opusenc` is 5 dB too loud here, because it forgets that Opus files should
    /// be quieter.
    #[test]
    fn works_without_an_album_gain() {
        let track = ("REPLAYGAIN_TRACK_GAIN", "-7.00dB");
        let expected = translated(&["R128_TRACK_GAIN=-3072"], 0);
        assert_eq!(translate(&[track]), expected);
        assert_eq!(translate(&[("R128_TRACK_GAIN", "5"), track]), expected);
    }

    #[test]
    fn respects_the_reference() {
        let album = ("REPLAYGAIN_ALBUM_GAIN", "-8 dB");
        let gain =
            |reference| translate(&[("REPLAYGAIN_REFERENCE_LOUDNESS", reference), album]).gain;
        assert_eq!(gain("89.0 dB"), -13 * 256);
        assert_eq!(gain("83.0 dB"), -7 * 256);
        assert_eq!(gain("-18.00 LUFS"), -13 * 256);
        assert_eq!(gain("nonsense"), -13 * 256);
    }

    #[test]
    fn survives_absurd_gains() {
        assert_eq!(
            translate(&[("REPLAYGAIN_ALBUM_GAIN", "999 dB")]).gain,
            i16::MAX
        );
        assert_eq!(translate(&[("REPLAYGAIN_ALBUM_GAIN", "NaN")]).gain, 0);
        assert_eq!(translate(&[("REPLAYGAIN_ALBUM_GAIN", "")]).gain, 0);
    }
}
