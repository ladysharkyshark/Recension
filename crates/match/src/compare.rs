//! Compares an album's files with one release.

use std::collections::HashSet;
use std::fmt;
use std::time::Duration;

use pathfinding::kuhn_munkres::kuhn_munkres;
use pathfinding::matrix::Matrix;
use recension_core::text::{count, fold};

use crate::files::{Files, Song};
use crate::release::{Release, Track};
use crate::title::Title;

/// Pairs that are less similar than this have nothing to do with each other.
const RELATED: f64 = 0.35;

/// How the files and a release compare.
#[derive(Clone, Debug, PartialEq)]
pub struct Comparison {
    /// Which song is which track, in the order of the songs.
    pub pairs: Vec<Pair>,
    /// Tracks that no file has.
    pub missing: Vec<Place>,
    /// Songs that aren't on the release, as positions in [`Files::songs`].
    pub extra: Vec<usize>,
    /// How many discs were left out because they're videos.
    pub videos: usize,
    /// How similar the album titles are, from 0 to 1.
    pub title: Option<f64>,
    /// How similar the artists are, from 0 to 1.
    pub artist: Option<f64>,
    /// Whether the barcodes are the same.
    pub barcode: Agreement,
    /// Whether the dates are the same.
    pub date: Agreement,
    /// Whether the label's numbers are the same.
    pub catalog_number: Agreement,
    /// Whether the labels are the same.
    pub label: Agreement,
    /// Whether both came on the same kind of disc.
    pub media: Agreement,
    /// Whether the countries are the same.
    pub country: Agreement,
}

/// A song and the track that it probably is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pair {
    /// The song's position in [`Files::songs`].
    pub song: usize,
    /// The track.
    pub track: Place,
    /// How similar the titles are, from 0 to 1.
    pub title: f64,
    /// How far apart the lengths are, if the release has any.
    pub difference: Option<Duration>,
    /// Whether they share an ISRC, if both have any.
    pub isrc: Option<bool>,
}

/// Where a track is on a release.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Place {
    /// The disc's position in [`Release::discs`].
    pub disc: usize,
    /// The track's position in [`Disc::tracks`](crate::release::Disc::tracks).
    pub track: usize,
}

/// Whether the files and the release say the same about something.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Agreement {
    /// One of them doesn't say.
    #[default]
    Unknown,
    /// They agree.
    Same,
    /// They agree as far as both say, like the same year without a day.
    Similar,
    /// They contradict each other.
    Different,
}

impl Comparison {
    /// Compares `files` with `release`.
    #[must_use]
    pub fn new(files: &Files, release: &Release) -> Self {
        let similarity = |ours: &Option<String>, theirs: &str| {
            Some(Title::new(ours.as_deref()?).similarity(&Title::new(theirs)))
        };
        let (places, videos) = places(release, files.songs.len());
        let (pairs, missing, extra) = assign(files, release, &places);
        Self {
            pairs,
            missing,
            extra,
            videos,
            title: similarity(&files.title, &release.title),
            artist: similarity(&files.artist, &release.artist),
            barcode: compare(
                files.barcode.as_deref().and_then(barcode),
                release.barcode.as_deref().and_then(barcode),
            ),
            date: dates(files.date.as_deref(), release.date.as_deref()),
            catalog_number: one_of(
                files.catalog_number.as_deref().and_then(catalog_number),
                release
                    .labels
                    .iter()
                    .filter_map(|label| catalog_number(label.catalog_number.as_deref()?)),
            ),
            label: one_of(
                files.label.as_deref().map(fold),
                release
                    .labels
                    .iter()
                    .filter_map(|label| Some(fold(label.name.as_deref()?))),
            ),
            media: media(files, release),
            country: one_of(files.country.clone(), release.countries.iter().cloned()),
        }
    }

    /// How well the songs fit, from 0 to 1. This decides whether it's the right
    /// album, so it doesn't consider what only distinguishes editions.
    #[must_use]
    pub fn fit(&self) -> f64 {
        let tracks: f64 = self.pairs.iter().map(Pair::similarity).sum();
        let parts = [
            (Some(tracks / self.places()), 0.75),
            (self.title, 0.15),
            (self.artist, 0.1),
        ];
        let known = parts
            .iter()
            .filter_map(|&(value, weight)| Some((value?, weight)));
        let (sum, weights) = known.fold((0.0, 0.0), |(sum, weights), (value, weight)| {
            (sum + value * weight, weights + weight)
        });
        sum / weights
    }

    /// How well the edition fits. Only useful for comparing it with other
    /// editions of the same album.
    #[must_use]
    pub fn edition(&self) -> f64 {
        let lengths = self.pairs.iter().map(|pair| match pair.difference {
            Some(difference) => (1.0 - (difference.as_secs_f64() - 0.5) / 5.0).clamp(0.0, 1.0),
            // Better than being wrong, but not as good as being right.
            None => 0.8,
        });
        let titles = self.pairs.iter().map(|pair| pair.title);
        let songs = 5.0 * (lengths.sum::<f64>() + titles.sum::<f64>()) / self.places();

        let isrcs: Vec<_> = self.pairs.iter().filter_map(|pair| pair.isrc).collect();
        #[expect(clippy::cast_precision_loss, reason = "albums aren't that long")]
        let isrcs = if isrcs.is_empty() {
            0.0
        } else {
            let same = isrcs.iter().filter(|&&same| same).count();
            2.0 * same as f64 / isrcs.len() as f64 - 1.0
        };

        songs
            + isrcs
            + 2.0 * self.title.unwrap_or(1.0)
            + self.barcode.points(5.0, 0.0, -1.0)
            + self.date.points(2.0, 1.0, -1.0)
            + self.catalog_number.points(1.0, 0.0, 0.0)
            + self.label.points(0.5, 0.0, 0.0)
            + self.media.points(1.0, 0.5, -1.0)
            // Many files name a country that has nothing to do with the edition.
            + self.country.points(0.25, 0.0, 0.0)
    }

    /// Whether every song has a track, and the other way around.
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.missing.is_empty() && self.extra.is_empty()
    }

    /// The largest difference between the lengths of a song and its track.
    #[must_use]
    pub fn largest_difference(&self) -> Option<Duration> {
        self.pairs.iter().filter_map(|pair| pair.difference).max()
    }

    /// The difference that half of the songs stay below.
    pub(crate) fn typical_difference(&self) -> Option<Duration> {
        let known = self.pairs.iter().filter_map(|pair| pair.difference);
        let mut differences: Vec<_> = known.collect();
        differences.sort_unstable();
        differences.get(differences.len() / 2).copied()
    }

    /// What speaks for and against this release, the most important first.
    #[must_use]
    pub fn reasons(&self) -> Vec<Reason> {
        let mut reasons = Vec::new();
        if self.is_complete() {
            reasons.push(Reason::SameTracks(self.pairs.len()));
        }
        if !self.missing.is_empty() {
            reasons.push(Reason::Missing(self.missing.len()));
        }
        if !self.extra.is_empty() {
            reasons.push(Reason::Extra(self.extra.len()));
        }
        reasons.push(match self.largest_difference() {
            Some(difference) => Reason::Lengths(difference),
            None => Reason::NoLengths,
        });
        let facts = [
            (Fact::Barcode, self.barcode),
            (Fact::CatalogNumber, self.catalog_number),
            (Fact::Date, self.date),
            (Fact::Media, self.media),
            (Fact::Label, self.label),
        ];
        reasons.extend(
            facts
                .into_iter()
                .filter_map(|(fact, agreement)| match agreement {
                    Agreement::Same => Some(Reason::Same(fact)),
                    Agreement::Different => Some(Reason::Differs(fact)),
                    Agreement::Similar | Agreement::Unknown => None,
                }),
        );
        if self.videos > 0 {
            reasons.push(Reason::Videos(self.videos));
        }
        reasons
    }

    /// How many songs and tracks there are, with each pair counting once.
    #[expect(clippy::cast_precision_loss, reason = "albums aren't that long")]
    fn places(&self) -> f64 {
        (self.pairs.len() + self.missing.len() + self.extra.len()).max(1) as f64
    }
}

impl Pair {
    fn similarity(&self) -> f64 {
        similarity(self.title, self.difference)
    }
}

fn similarity(title: f64, difference: Option<Duration>) -> f64 {
    match difference {
        Some(difference) => {
            let length = (1.0 - (difference.as_secs_f64() - 1.0) / 9.0).clamp(0.0, 1.0);
            f64::midpoint(title, length)
        }
        None => title,
    }
}

impl Agreement {
    const fn points(self, same: f64, similar: f64, different: f64) -> f64 {
        match self {
            Self::Unknown => 0.0,
            Self::Same => same,
            Self::Similar => similar,
            Self::Different => different,
        }
    }
}

/// Something that speaks for or against a release.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// All of this many songs are on it, and nothing else.
    SameTracks(usize),
    /// This many of its tracks have no file.
    Missing(usize),
    /// This many files aren't on it.
    Extra(usize),
    /// The largest difference between two lengths.
    Lengths(Duration),
    /// It has no lengths to compare.
    NoLengths,
    /// The files and the release agree on this.
    Same(Fact),
    /// They contradict each other on this.
    Differs(Fact),
    /// It has this many video discs, which don't count.
    Videos(usize),
}

/// Something that distinguishes editions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(missing_docs, reason = "the names say it")]
pub enum Fact {
    Barcode,
    CatalogNumber,
    Date,
    Media,
    Label,
}

impl Reason {
    /// Whether it speaks against the release.
    #[must_use]
    pub fn is_against(self) -> bool {
        match self {
            Self::Missing(_) | Self::Extra(_) | Self::Differs(_) => true,
            Self::Lengths(difference) => difference > Duration::from_secs(3),
            Self::SameTracks(_) | Self::NoLengths | Self::Same(_) | Self::Videos(_) => false,
        }
    }
}

/// Like `same barcode` or `2 tracks missing`.
impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::SameTracks(tracks) => write!(f, "same {}", count(tracks, "track")),
            Self::Missing(tracks) => write!(f, "{} missing", count(tracks, "track")),
            Self::Extra(files) => write!(f, "{} not on it", count(files, "file")),
            Self::Lengths(difference) if difference <= Duration::from_secs(1) => {
                f.write_str("lengths within 1 second")
            }
            Self::Lengths(difference) => {
                // Rounding down would promise too much.
                let seconds = difference.as_secs_f64().ceil();
                write!(f, "lengths up to {seconds} seconds apart")
            }
            Self::NoLengths => f.write_str("no lengths to compare"),
            Self::Same(fact) => write!(f, "same {fact}"),
            Self::Differs(fact) => write!(f, "different {fact}"),
            Self::Videos(discs) => write!(f, "{} left out", count(discs, "video disc")),
        }
    }
}

impl fmt::Display for Fact {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Barcode => "barcode",
            Self::CatalogNumber => "catalogue number",
            Self::Date => "date",
            Self::Media => "medium",
            Self::Label => "label",
        })
    }
}

/// The tracks to look for, and how many video discs were left out.
fn places(release: &Release, songs: usize) -> (Vec<Place>, usize) {
    let of = |with_videos: bool| -> Vec<Place> {
        let discs = release.discs.iter().enumerate();
        discs
            .filter(|(_, disc)| with_videos || !disc.is_video())
            .flat_map(|(disc, contents)| {
                (0..contents.tracks.len()).map(move |track| Place { disc, track })
            })
            .collect()
    };
    let audio = of(false);
    // Someone could have extracted the sound of a video.
    if audio.is_empty() || songs > audio.len() {
        return (of(true), 0);
    }
    let videos = release.discs.iter().filter(|disc| disc.is_video()).count();
    (audio, videos)
}

/// Finds the best track for each song, so that all of them together fit best.
fn assign(
    files: &Files,
    release: &Release,
    places: &[Place],
) -> (Vec<Pair>, Vec<Place>, Vec<usize>) {
    let songs = &files.songs;
    if songs.is_empty() || places.is_empty() {
        return (Vec::new(), places.to_vec(), (0..songs.len()).collect());
    }
    let track = |place: Place| &release.discs[place.disc].tracks[place.track];
    let song_titles: Vec<_> = songs.iter().map(|song| Title::new(&song.title)).collect();
    let track_titles: Vec<_> = places
        .iter()
        .map(|&place| Title::new(&track(place).title))
        .collect();
    let pair = |song: usize, column: usize| {
        let place = places[column];
        let track = track(place);
        let isrc = share_isrc(&songs[song], track);
        let title = song_titles[song].similarity(&track_titles[column]);
        Pair {
            song,
            track: place,
            // The title could be in another language.
            title: if isrc == Some(true) {
                title.max(0.9)
            } else {
                title
            },
            difference: track
                .length
                .map(|length| length.abs_diff(songs[song].length)),
            isrc,
        }
    };

    // The algorithm wants a column for every row. Those past the end stand for
    // no track.
    let columns = songs.len().max(places.len());
    let weights = Matrix::from_fn(songs.len(), columns, |(song, column)| {
        if column >= places.len() {
            return 0;
        }
        let similarity = pair(song, column).similarity();
        if similarity < RELATED {
            return 0;
        }
        let bonus = position_bonus(&songs[song], song, places, column, release);
        #[expect(clippy::cast_possible_truncation, reason = "it's at most 1.1")]
        let weight = ((similarity + bonus) * 1_000_000.0) as i64;
        weight
    });
    let (_, columns) = kuhn_munkres(&weights);

    let mut free: HashSet<usize> = (0..places.len()).collect();
    let mut pairs = Vec::new();
    let mut extra = Vec::new();
    for (song, column) in columns.into_iter().enumerate() {
        if weights[(song, column)] == 0 {
            extra.push(song);
        } else {
            free.remove(&column);
            pairs.push(pair(song, column));
        }
    }
    let mut missing: Vec<_> = free.into_iter().map(|column| places[column]).collect();
    missing.sort_unstable();
    (pairs, missing, extra)
}

/// Position only decides between tracks that are equally similar, like two
/// interludes with the same title.
fn position_bonus(
    song: &Song,
    index: usize,
    places: &[Place],
    column: usize,
    release: &Release,
) -> f64 {
    let place = places[column];
    let track = &release.discs[place.disc].tracks[place.track];
    let same_number = song.number == Some(track.position);
    let same_disc = song.disc.is_none_or(|disc| disc as usize == place.disc + 1);
    if same_number && same_disc {
        0.1
    } else if index == column {
        0.05
    } else {
        0.0
    }
}

fn share_isrc(song: &Song, track: &Track) -> Option<bool> {
    if song.isrcs.is_empty() || track.isrcs.is_empty() {
        return None;
    }
    Some(song.isrcs.iter().any(|code| track.isrcs.contains(code)))
}

fn compare<T: PartialEq>(ours: Option<T>, theirs: Option<T>) -> Agreement {
    one_of(ours, theirs.into_iter())
}

fn one_of<T: PartialEq>(ours: Option<T>, theirs: impl Iterator<Item = T>) -> Agreement {
    let mut theirs = theirs.peekable();
    match ours {
        Some(ours) if theirs.peek().is_some() => {
            if theirs.any(|theirs| theirs == ours) {
                Agreement::Same
            } else {
                Agreement::Different
            }
        }
        _ => Agreement::Unknown,
    }
}

/// Only the digits. American barcodes are European ones without the first zero.
fn barcode(text: &str) -> Option<String> {
    let digits: String = text.chars().filter(char::is_ascii_digit).collect();
    let digits = digits.trim_start_matches('0');
    (!digits.is_empty()).then(|| digits.to_owned())
}

/// People disagree about spaces and dashes in these. `[none]` is what
/// MusicBrainz writes if there's no number.
fn catalog_number(text: &str) -> Option<String> {
    let mut number = fold(text);
    number.retain(char::is_alphanumeric);
    (!number.is_empty() && number != "none").then_some(number)
}

fn media(files: &Files, release: &Release) -> Agreement {
    let Some(ours) = files.media.as_deref().map(fold) else {
        return Agreement::Unknown;
    };
    let theirs: Vec<_> = release
        .discs
        .iter()
        .filter(|disc| !disc.is_video())
        .filter_map(|disc| Some(fold(disc.format.as_deref()?)))
        .collect();
    // `Enhanced CD` and `CD` are both CDs, but not the same.
    let kind = |format: &str| format.rsplit(' ').next().map(str::to_owned);
    match one_of(Some(&ours), theirs.iter()) {
        Agreement::Different if theirs.iter().any(|format| kind(format) == kind(&ours)) => {
            Agreement::Similar
        }
        agreement => agreement,
    }
}

fn dates(ours: Option<&str>, theirs: Option<&str>) -> Agreement {
    let (Some(ours), Some(theirs)) = (ours, theirs) else {
        return Agreement::Unknown;
    };
    if ours == theirs && ours.len() > 4 {
        return Agreement::Same;
    }
    match (ours.get(..4), theirs.get(..4)) {
        (Some(ours), Some(theirs)) if ours == theirs => Agreement::Similar,
        (Some(_), Some(_)) => Agreement::Different,
        _ => Agreement::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn barcodes_ignore_leading_zeros() {
        let same = |a, b| compare(barcode(a), barcode(b));
        assert_eq!(same("00606949354428", "606949354428"), Agreement::Same);
        assert_eq!(same("606949354428", "606949354429"), Agreement::Different);
        assert_eq!(same("", "606949354429"), Agreement::Unknown);
    }

    #[test]
    fn dates_can_be_incomplete() {
        let same = |a, b| dates(Some(a), Some(b));
        assert_eq!(same("1997-09-22", "1997-09-22"), Agreement::Same);
        // Many programs write this if they only know the year.
        assert_eq!(same("2009-01-01", "2009-05-19"), Agreement::Similar);
        assert_eq!(same("1997", "1997-09-22"), Agreement::Similar);
        assert_eq!(same("1997", "1998"), Agreement::Different);
        assert_eq!(same("", "1998"), Agreement::Unknown);
    }

    #[test]
    fn catalog_numbers_ignore_punctuation() {
        assert_eq!(catalog_number("CRECD 139"), catalog_number("crecd-139"));
        assert_eq!(catalog_number("[none]"), None);
    }
}
