//! What a file's tags say.
//!
//! [`Tags`] keeps everything exactly as it was in the file. [`Key`] knows which
//! names mean what.

use std::sync::Arc;

/// The tags of one file, in their original order.
///
/// Names repeat, and their case is whatever the file used. Every format uses
/// the names from Vorbis comments, so reading other formats means translating.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tags {
    entries: Vec<Entry>,
}

/// One item in a file's tags.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    /// A name and a value.
    Field {
        /// The name, such as `TITLE`. Shared, because every track has the same.
        name: Arc<str>,
        /// The value, which may be empty.
        value: String,
    },
    /// Bytes that should have been a field, but aren't valid. Kept so that
    /// nothing disappears unnoticed.
    Malformed(Vec<u8>),
}

impl Tags {
    /// Adds a field at the end.
    pub fn push(&mut self, name: impl Into<Arc<str>>, value: impl Into<String>) {
        self.entries.push(Entry::Field {
            name: name.into(),
            value: value.into(),
        });
    }

    /// Replaces the values of the field called `name`, whatever its case. The new ones
    /// go where the first old one was, or to the end. Without values, it's gone.
    pub fn set<V: Into<String>>(
        &mut self,
        name: impl Into<Arc<str>>,
        values: impl IntoIterator<Item = V>,
    ) {
        let name = name.into();
        let is_old = |entry: &Entry| matches!(entry, Entry::Field { name: old, .. } if old.eq_ignore_ascii_case(&name));
        let position = self.entries.iter().position(is_old);
        self.entries.retain(|entry| !is_old(entry));
        let position = position.unwrap_or(self.entries.len());
        let new = values.into_iter().map(|value| Entry::Field {
            name: name.clone(),
            value: value.into(),
        });
        self.entries.splice(position..position, new);
    }

    /// Everything, in the order of the file.
    #[must_use]
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Whether any entry is [`Malformed`](Entry::Malformed).
    #[must_use]
    pub fn has_malformed(&self) -> bool {
        self.entries
            .iter()
            .any(|entry| matches!(entry, Entry::Malformed(_)))
    }

    /// The values for `key`, skipping blank ones.
    pub fn all(&self, key: Key) -> impl Iterator<Item = &str> {
        key.names().iter().flat_map(|&wanted| {
            self.entries.iter().filter_map(move |entry| match entry {
                Entry::Field { name, value } if name.eq_ignore_ascii_case(wanted) => {
                    let value = value.trim_matches(|c: char| c.is_whitespace() || c == '\0');
                    (!value.is_empty()).then_some(value)
                }
                _ => None,
            })
        })
    }

    /// The values of the field called `name`, whatever its case. Other names for the
    /// same thing don't count.
    pub fn named(&self, name: &str) -> impl Iterator<Item = &str> {
        self.entries.iter().filter_map(move |entry| match entry {
            Entry::Field { name: own, value } if own.eq_ignore_ascii_case(name) => {
                Some(value.as_str())
            }
            _ => None,
        })
    }

    /// The first value for `key` that isn't blank.
    #[must_use]
    pub fn first(&self, key: Key) -> Option<&str> {
        self.all(key).next()
    }

    /// The number at the start of `key`'s value, so both `3` and `03/12` are 3.
    #[must_use]
    pub fn number(&self, key: Key) -> Option<u32> {
        let value = self.first(key)?;
        value.split('/').next()?.trim().parse().ok()
    }

    /// How many discs the album has. Some programs only write it after the disc's
    /// number, like `1/2`.
    #[must_use]
    pub fn disc_total(&self) -> Option<u32> {
        self.number(Key::DiscTotal).or_else(|| {
            let (_, total) = self.first(Key::DiscNumber)?.split_once('/')?;
            total.trim().parse().ok()
        })
    }
}

impl FromIterator<Entry> for Tags {
    fn from_iter<I: IntoIterator<Item = Entry>>(entries: I) -> Self {
        let mut entries: Vec<_> = entries.into_iter().collect();
        // Up to half of it can be unused, which adds up over a whole library.
        entries.shrink_to_fit();
        Self { entries }
    }
}

/// The meaning of a tag, whatever name it goes by.
///
/// The names follow [Picard's mapping][picard]. Its *variables* have different
/// names from the tags it writes, so take care when comparing with Picard.
///
/// [picard]: https://picard-docs.musicbrainz.org/en/appendices/tag_mapping.html
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    /// The track's title.
    Title,
    /// The track's artist, as one string.
    Artist,
    /// The track's artists, with one name per value. Picard writes this next to
    /// [`Artist`](Self::Artist).
    Artists,
    /// The album's title.
    Album,
    /// The album's artist, as one string.
    AlbumArtist,
    /// The album's artist as it should be sorted, like `Beatles, The`.
    AlbumArtistSort,
    /// The track's position on its disc.
    TrackNumber,
    /// The disc's position in the album.
    DiscNumber,
    /// How many discs the album has.
    DiscTotal,
    /// When this edition came out.
    Date,
    /// When the album first came out.
    OriginalDate,
    /// Lyrics, with or without timestamps.
    Lyrics,
    /// The MusicBrainz ID of the recording, which albums can share.
    ///
    /// Stored as `MUSICBRAINZ_TRACKID`, for historical reasons.
    RecordingId,
    /// The MusicBrainz ID of the track, which belongs to one album.
    TrackId,
    /// The MusicBrainz ID of the album, which they call a release.
    AlbumId,
    /// The MusicBrainz ID of the release group, which is all editions of an
    /// album together.
    GroupId,
    /// The number under this edition's barcode.
    Barcode,
    /// The label's own number for this edition.
    CatalogNumber,
    /// Who released this edition.
    Label,
    /// What this edition came on, like `CD` or `Digital Media`.
    Media,
    /// Where this edition came out, as a two-letter code.
    Country,
    /// The code that record companies give a recording.
    Isrc,
    /// `1` if the song is explicit, `2` if it's the clean version.
    Advisory,
}

impl Key {
    /// The names that mean this, with the preferred one first.
    #[must_use]
    pub const fn names(self) -> &'static [&'static str] {
        match self {
            Self::Title => &["TITLE"],
            Self::Artist => &["ARTIST"],
            Self::Artists => &["ARTISTS"],
            Self::Album => &["ALBUM"],
            Self::AlbumArtist => &["ALBUMARTIST", "ALBUM ARTIST"],
            Self::AlbumArtistSort => &["ALBUMARTISTSORT"],
            Self::TrackNumber => &["TRACKNUMBER"],
            Self::DiscNumber => &["DISCNUMBER"],
            Self::DiscTotal => &["DISCTOTAL", "TOTALDISCS"],
            Self::Date => &["DATE"],
            Self::OriginalDate => &["ORIGINALDATE"],
            Self::Lyrics => &["LYRICS", "SYNCEDLYRICS", "UNSYNCEDLYRICS"],
            Self::RecordingId => &["MUSICBRAINZ_TRACKID"],
            Self::TrackId => &["MUSICBRAINZ_RELEASETRACKID"],
            Self::AlbumId => &["MUSICBRAINZ_ALBUMID"],
            Self::GroupId => &["MUSICBRAINZ_RELEASEGROUPID"],
            // The names after the first aren't Picard's. Shops and rippers
            // write them.
            Self::Barcode => &["BARCODE", "UPC", "EAN"],
            Self::CatalogNumber => &["CATALOGNUMBER", "LABELNO", "CATALOG"],
            Self::Label => &["LABEL", "PUBLISHER", "ORGANIZATION"],
            Self::Media => &["MEDIA", "SOURCEMEDIA"],
            Self::Country => &["RELEASECOUNTRY"],
            Self::Isrc => &["ISRC"],
            Self::Advisory => &["ITUNESADVISORY"],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(fields: &[(&str, &str)]) -> Tags {
        let mut tags = Tags::default();
        for &(name, value) in fields {
            tags.push(name, value);
        }
        tags
    }

    #[test]
    fn finds_every_value_whatever_the_case() {
        let tags = tags(&[("ARTIST", "a"), ("title", "t"), ("Artist", "b")]);
        assert_eq!(tags.all(Key::Artist).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(tags.first(Key::Title), Some("t"));
        assert_eq!(tags.first(Key::Album), None);
    }

    #[test]
    fn finds_names_that_other_programs_use() {
        let tags = tags(&[("upc", "1"), ("Publisher", "l"), ("LabelNo", "n")]);
        assert_eq!(tags.first(Key::Barcode), Some("1"));
        assert_eq!(tags.first(Key::Label), Some("l"));
        assert_eq!(tags.first(Key::CatalogNumber), Some("n"));
    }

    #[test]
    fn treats_blank_values_as_missing() {
        let tags = tags(&[("TITLE", ""), ("TITLE", " \0"), ("ALBUM", " x ")]);
        assert_eq!(tags.first(Key::Title), None);
        assert_eq!(tags.first(Key::Album), Some("x"));
    }

    #[test]
    fn reads_numbers() {
        let number = |value| tags(&[("TRACKNUMBER", value)]).number(Key::TrackNumber);
        assert_eq!(number("3"), Some(3));
        assert_eq!(number("03/12"), Some(3));
        assert_eq!(number("A1"), None);
        assert_eq!(number("/12"), None);
    }

    #[test]
    fn sets_values_in_place() {
        let mut tags = tags(&[
            ("ALBUM", "a"),
            ("artist", "b"),
            ("TITLE", "t"),
            ("Artist", "c"),
        ]);
        tags.set("ARTIST", ["x", "y"]);
        tags.set("album", [""; 0]);
        tags.set("DATE", ["1997"]);
        let fields = [
            ("ARTIST", "x"),
            ("ARTIST", "y"),
            ("TITLE", "t"),
            ("DATE", "1997"),
        ];
        assert_eq!(tags, self::tags(&fields));
    }

    /// The easiest of Picard's names to get wrong.
    #[test]
    fn track_id_means_recording() {
        let tags = tags(&[
            ("MUSICBRAINZ_TRACKID", "recording"),
            ("MUSICBRAINZ_RELEASETRACKID", "track"),
        ]);
        assert_eq!(tags.first(Key::RecordingId), Some("recording"));
        assert_eq!(tags.first(Key::TrackId), Some("track"));
    }

    #[test]
    fn notices_malformed_entries() {
        assert!(!tags(&[("TITLE", "t")]).has_malformed());
        assert!(Tags::from_iter([Entry::Malformed(b"garbage".to_vec())]).has_malformed());
    }
}
