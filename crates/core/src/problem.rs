//! What is missing or wrong.

use std::fmt;

use crate::tags::{Key, Tags};
use crate::track::Track;

/// Something to fix about a track or an album.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Problem {
    /// No lyrics, neither beside the track nor inside it.
    NoLyrics,
    /// There are lyrics, but without timestamps.
    UnsyncedLyrics,
    /// An album without any cover.
    NoCover,
    /// The cover is only inside the tracks, not in the album's folder.
    EmbeddedCoverOnly,
    /// No MusicBrainz ID for the recording.
    NoRecordingId,
    /// No MusicBrainz ID for the album.
    NoAlbumId,
    /// Lossless, but not 16-bit FLAC at 44.1 or 48 kHz.
    NonstandardFormat,
    /// A basic tag is missing.
    MissingTag(Key),
    /// A FLAC file with ID3 tags.
    StrayId3,
    /// Some tags are damaged.
    MalformedTags,
}

/// The groups that problems are counted and filtered by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ProblemKind {
    /// Missing or unsynced lyrics.
    Lyrics,
    /// Missing or embedded-only covers.
    Cover,
    /// Missing MusicBrainz IDs.
    MusicBrainz,
    /// Files that need converting.
    Format,
    /// Missing or damaged tags.
    Tags,
    /// Files that couldn't be read at all.
    Unreadable,
}

impl ProblemKind {
    /// Every kind, in the order to show them.
    pub const ALL: [Self; 6] = [
        Self::Lyrics,
        Self::Cover,
        Self::MusicBrainz,
        Self::Format,
        Self::Tags,
        Self::Unreadable,
    ];

    /// The word for it in commands.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Lyrics => "lyrics",
            Self::Cover => "cover",
            Self::MusicBrainz => "mbid",
            Self::Format => "format",
            Self::Tags => "tags",
            Self::Unreadable => "unreadable",
        }
    }

    /// What it means, in a few words.
    #[must_use]
    pub const fn meaning(self) -> &'static str {
        match self {
            Self::Lyrics => "missing or unsynced lyrics",
            Self::Cover => "no cover in the folder",
            Self::MusicBrainz => "missing MusicBrainz IDs",
            Self::Format => "not 16-bit FLAC at 44.1 or 48 kHz",
            Self::Tags => "missing or damaged tags",
            Self::Unreadable => "couldn't be read",
        }
    }

    /// What [`Library::count`](crate::library::Library::count) counts for it.
    #[must_use]
    pub const fn counts(self) -> &'static str {
        match self {
            Self::Cover => "album",
            Self::Unreadable => "file",
            Self::Lyrics | Self::MusicBrainz | Self::Format | Self::Tags => "track",
        }
    }
}

impl Problem {
    /// The group this belongs to.
    #[must_use]
    pub const fn kind(self) -> ProblemKind {
        match self {
            Self::NoLyrics | Self::UnsyncedLyrics => ProblemKind::Lyrics,
            Self::NoCover | Self::EmbeddedCoverOnly => ProblemKind::Cover,
            Self::NoRecordingId | Self::NoAlbumId => ProblemKind::MusicBrainz,
            Self::NonstandardFormat => ProblemKind::Format,
            Self::MissingTag(_) | Self::StrayId3 | Self::MalformedTags => ProblemKind::Tags,
        }
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoLyrics => "no lyrics",
            Self::UnsyncedLyrics => "unsynced lyrics",
            Self::NoCover => "no cover",
            Self::EmbeddedCoverOnly => "no cover file, only embedded",
            Self::NoRecordingId => "no recording ID",
            Self::NoAlbumId => "no album ID",
            Self::NonstandardFormat => "needs converting",
            Self::MissingTag(key) => return write!(f, "no {}", key.names()[0]),
            Self::StrayId3 => "ID3 tags in a FLAC file",
            Self::MalformedTags => "damaged tags",
        })
    }
}

/// The lyrics files that belong to a track.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct LyricsFiles {
    pub synced: bool,
    pub plain: bool,
}

/// Everything wrong with a track on its own.
pub(crate) fn check_track(track: &Track, lyrics: LyricsFiles) -> Vec<Problem> {
    let tags = &track.tags;
    let mut problems = Vec::new();

    if !lyrics.synced && !tags.all(Key::Lyrics).any(has_timestamps) {
        problems.push(if lyrics.plain || tags.first(Key::Lyrics).is_some() {
            Problem::UnsyncedLyrics
        } else {
            Problem::NoLyrics
        });
    }
    if tags.first(Key::RecordingId).is_none() {
        problems.push(Problem::NoRecordingId);
    }
    if tags.first(Key::AlbumId).is_none() {
        problems.push(Problem::NoAlbumId);
    }
    if !track.audio.is_standard_format() {
        problems.push(Problem::NonstandardFormat);
    }
    problems.extend(missing_tags(tags).map(Problem::MissingTag));
    if track.audio.has_stray_id3 {
        problems.push(Problem::StrayId3);
    }
    if tags.has_malformed() {
        problems.push(Problem::MalformedTags);
    }
    problems
}

fn missing_tags(tags: &Tags) -> impl Iterator<Item = Key> {
    [Key::Title, Key::Artist, Key::Album, Key::TrackNumber]
        .into_iter()
        .filter(|&key| tags.first(key).is_none())
}

/// Whether any line starts like `[01:23`. Lines like `[ar:Björk]` don't count.
fn has_timestamps(lyrics: &str) -> bool {
    lyrics.lines().any(|line| {
        let Some((minutes, rest)) = line
            .trim_start()
            .strip_prefix('[')
            .and_then(|line| line.split_once(':'))
        else {
            return false;
        };
        !minutes.is_empty()
            && minutes.bytes().all(|b| b.is_ascii_digit())
            && rest.starts_with(|c: char| c.is_ascii_digit())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_timestamps() {
        assert!(has_timestamps("[ar:Björk]\n[00:12.34]Hello"));
        assert!(has_timestamps("  [1:02] Hello"));
        assert!(!has_timestamps("[ar:Björk]\nHello"));
        assert!(!has_timestamps("[Chorus]\nHello"));
        assert!(!has_timestamps("Meet me at 10:30"));
    }
}
