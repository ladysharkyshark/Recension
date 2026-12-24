//! What an album's files say about it.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use recension_core::tags::Key;
use recension_core::track::Track;

/// An album as its files describe it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Files {
    /// The songs, in the order of the album.
    pub songs: Vec<Song>,
    /// The album's title.
    pub title: Option<String>,
    /// The album's artist. Without one, the artist that all songs share.
    pub artist: Option<String>,
    /// The MusicBrainz ID of the release.
    pub release: Option<String>,
    /// The MusicBrainz ID of the release group.
    pub group: Option<String>,
    /// When this edition came out.
    pub date: Option<String>,
    /// The number under the barcode.
    pub barcode: Option<String>,
    /// The label's number for it.
    pub catalog_number: Option<String>,
    /// The label.
    pub label: Option<String>,
    /// What it came on.
    pub media: Option<String>,
    /// Where it came out.
    pub country: Option<String>,
}

/// One of the files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Song {
    /// The title. Without one, whatever the file name suggests.
    pub title: String,
    /// The disc it says it's on.
    pub disc: Option<u32>,
    /// The position it says it has.
    pub number: Option<u32>,
    /// How long it plays.
    pub length: Duration,
    /// The codes that record companies gave the recording.
    pub isrcs: Vec<String>,
}

impl Files {
    /// Collects what the tracks of one album say. They should be in order.
    #[must_use]
    pub fn new<'a>(tracks: impl IntoIterator<Item = &'a Track>) -> Self {
        let tracks: Vec<_> = tracks.into_iter().collect();
        // A single file with a wrong tag shouldn't decide anything.
        let common = |key| most_common(tracks.iter().filter_map(|track| track.tags.first(key)));
        let shared_artist = || {
            let mut artists = tracks.iter().map(|track| track.tags.first(Key::Artist));
            let first = artists.next()??;
            artists
                .all(|artist| artist == Some(first))
                .then(|| first.to_owned())
        };
        Self {
            title: common(Key::Album),
            artist: common(Key::AlbumArtist).or_else(shared_artist),
            release: common(Key::AlbumId).map(|id| id.to_ascii_lowercase()),
            group: common(Key::GroupId).map(|id| id.to_ascii_lowercase()),
            date: common(Key::Date),
            barcode: common(Key::Barcode),
            catalog_number: common(Key::CatalogNumber),
            label: common(Key::Label),
            media: common(Key::Media),
            country: common(Key::Country),
            songs: tracks.iter().map(|track| song(track)).collect(),
        }
    }
}

fn song(track: &Track) -> Song {
    let title = track.tags.first(Key::Title).map(str::to_owned);
    Song {
        title: title.unwrap_or_else(|| title_from_name(&track.path)),
        disc: track.tags.number(Key::DiscNumber),
        number: track.tags.number(Key::TrackNumber),
        length: track.audio.duration,
        // Some programs join repeated tags into one.
        isrcs: track
            .tags
            .all(Key::Isrc)
            .flat_map(|codes| codes.split([';', '/', ',']))
            .map(|code| code.trim().replace('-', "").to_ascii_uppercase())
            .filter(|code| !code.is_empty())
            .collect(),
    }
}

/// The first of the most common values, so that the result is always the same.
fn most_common<'a>(values: impl Iterator<Item = &'a str>) -> Option<String> {
    let mut counts: HashMap<&str, (usize, usize)> = HashMap::new();
    for (position, value) in values.enumerate() {
        counts.entry(value).or_insert((0, position)).0 += 1;
    }
    let most = counts
        .into_iter()
        .max_by_key(|&(_, (count, first))| (count, usize::MAX - first));
    most.map(|(value, _)| value.to_owned())
}

/// `01 - Alison.flac` becomes `Alison`.
fn title_from_name(path: &Path) -> String {
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    let title = name
        .trim_start_matches(|c: char| c.is_ascii_digit())
        .trim_start_matches([' ', '-', '.', '_']);
    // `1979.flac` has no other title.
    if title.is_empty() { &*name } else { title }.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_most_common_value_wins_and_then_the_first() {
        let common = |values: &[&'static str]| most_common(values.iter().copied());
        assert_eq!(common(&["a", "b", "b"]).as_deref(), Some("b"));
        assert_eq!(common(&["b", "a"]).as_deref(), Some("b"));
        assert_eq!(common(&[]), None);
    }

    #[test]
    fn file_names_can_be_titles() {
        let title = |name| title_from_name(Path::new(name));
        assert_eq!(title("a/01 - Alison.flac"), "Alison");
        assert_eq!(title("03. Sing.mp3"), "Sing");
        assert_eq!(title("1979.flac"), "1979");
    }
}
