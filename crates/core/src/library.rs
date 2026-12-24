//! Which tracks form an album, and which ones match a search.

use std::cmp::{Ordering, Reverse};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::file::{FileKind, is_cover, is_disc_folder};
use crate::problem::{LyricsFiles, Problem, ProblemKind, check_track};
use crate::tags::{Entry, Key};
use crate::text::fold;
use crate::track::{Audio, Track};

/// Everything in a music library, sorted and checked.
///
/// This is a snapshot. After the files change, make a new one.
#[derive(Clone, Debug, Default)]
pub struct Library {
    albums: Vec<Album>,
    tracks: Vec<LibraryTrack>,
    unreadable: Vec<Unreadable>,
}

/// Tracks that belong together.
#[derive(Clone, Debug)]
pub struct Album {
    /// The folder with the album. If each disc has its own folder, this is the
    /// one around them.
    pub folder: PathBuf,
    /// The title, if any track has one.
    pub title: Option<String>,
    /// The album artist. Without one, the artist that all tracks share.
    pub artist: Option<String>,
    /// The year it first came out, or else the year of this edition.
    pub year: Option<u16>,
    /// The album's ID on MusicBrainz.
    pub musicbrainz_id: Option<String>,
    /// Cover images in its folders.
    pub covers: Vec<PathBuf>,
    /// What's wrong with the album as a whole. Its tracks have their own lists.
    pub problems: Vec<Problem>,
    /// Which of [`Library::tracks`] belong to it. Never empty.
    pub tracks: Range<usize>,
}

/// A track and its place in the library.
#[derive(Clone, Debug)]
pub struct LibraryTrack {
    /// The track itself.
    pub track: Track,
    /// Its album's position in [`Library::albums`].
    pub album: usize,
    /// Lyrics files with the same name as the track.
    pub lyrics: Vec<PathBuf>,
    /// What's wrong with it.
    pub problems: Vec<Problem>,
    /// Folded text to search in. Line breaks separate the fields.
    search_text: String,
}

/// An audio file that couldn't be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unreadable {
    /// Where it is, relative to the library's folder.
    pub path: PathBuf,
    /// Why.
    pub error: String,
}

/// Where to find a picture of an album's cover.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum CoverSource {
    /// In this file.
    File(PathBuf),
    /// Inside this track.
    Embedded(PathBuf),
}

/// Someone in the library, and what they're on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Artist {
    /// The name as it's written first. Case and accents can differ elsewhere.
    /// Missing for albums or tracks that don't name anyone.
    pub name: Option<String>,
    /// Albums, as positions in [`Library::albums`]. Never empty.
    pub albums: Vec<usize>,
    /// Tracks, as positions in [`Library::tracks`]. Never empty.
    pub tracks: Vec<usize>,
}

/// How to sort albums.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AlbumOrder {
    /// By artist, then year. This is the order of [`Library::albums`].
    #[default]
    Artist,
    /// By title.
    Title,
    /// By year, with the newest first.
    Year,
}

/// What to look for.
#[derive(Clone, Copy, Debug, Default)]
pub struct Filter<'a> {
    /// Words that must all appear, in any order. Case and accents don't matter.
    pub text: &'a str,
    /// Only show things with this kind of problem.
    pub problem: Option<ProblemKind>,
}

/// What a [`Filter`] found, as positions in the library's lists.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Matches {
    /// Albums with at least one matching track.
    pub albums: Vec<usize>,
    /// Matching tracks. A problem with the album counts for all its tracks.
    pub tracks: Vec<usize>,
    /// Unreadable files. Those only have a path to search in.
    pub unreadable: Vec<usize>,
}

impl Artist {
    /// Whether all these words are in the name, in any order. Case and accents
    /// don't matter.
    #[must_use]
    pub fn matches(&self, text: &str) -> bool {
        let name = fold(self.name.as_deref().unwrap_or_default());
        fold(text)
            .split_whitespace()
            .all(|word| name.contains(word))
    }
}

impl LibraryTrack {
    /// Where it is on its album, like `2-07` with a disc number or `07` without.
    #[must_use]
    pub fn position(&self) -> Option<String> {
        let track = self.track.tags.number(Key::TrackNumber)?;
        Some(match self.track.tags.number(Key::DiscNumber) {
            Some(disc) => format!("{disc}-{track:02}"),
            None => format!("{track:02}"),
        })
    }

    /// Its problems as text, like `no lyrics, no title`.
    #[must_use]
    pub fn describe_problems(&self) -> String {
        let problems: Vec<_> = self.problems.iter().map(Problem::to_string).collect();
        problems.join(", ")
    }
}

impl Library {
    /// Sorts out what belongs together and checks everything.
    ///
    /// `other_files` are the paths of everything that isn't audio. All paths
    /// have to be relative to the same folder. Their order doesn't matter.
    #[must_use]
    pub fn new(
        tracks: Vec<Track>,
        other_files: Vec<PathBuf>,
        mut unreadable: Vec<Unreadable>,
    ) -> Self {
        let nearby = Nearby::new(other_files);

        // Sorting needs the album's details, so work them out first.
        let mut described: Vec<_> = group(tracks)
            .into_iter()
            .map(|(folder, mut tracks)| {
                tracks.sort_by_cached_key(track_order);
                (describe(folder, &tracks), tracks)
            })
            .collect();
        described.sort_by_cached_key(|(album, tracks)| album_order(album, tracks));

        let mut library = Self::default();
        for (mut album, tracks) in described {
            album.covers = nearby.covers(&album.folder, &tracks);
            if album.covers.is_empty() {
                let embedded = tracks.iter().any(|track| track.audio.has_picture);
                album.problems.push(if embedded {
                    Problem::EmbeddedCoverOnly
                } else {
                    Problem::NoCover
                });
            }

            let start = library.tracks.len();
            album.tracks = start..start + tracks.len();
            for track in tracks {
                let lyrics = nearby.lyrics(&track.path);
                let has = |kind| lyrics.iter().any(|path| FileKind::of(path) == kind);
                let files = LyricsFiles {
                    synced: has(FileKind::SyncedLyrics),
                    plain: has(FileKind::Text),
                };
                library.tracks.push(LibraryTrack {
                    problems: check_track(&track, files),
                    search_text: search_text(&track),
                    album: library.albums.len(),
                    lyrics,
                    track,
                });
            }
            library.albums.push(album);
        }

        unreadable.sort_by(|a, b| a.path.cmp(&b.path));
        library.unreadable = unreadable;
        library
    }

    /// The albums, by artist, then year, then title.
    #[must_use]
    pub fn albums(&self) -> &[Album] {
        &self.albums
    }

    /// The tracks, in the order of their albums.
    #[must_use]
    pub fn tracks(&self) -> &[LibraryTrack] {
        &self.tracks
    }

    /// The files that couldn't be read, by path.
    #[must_use]
    pub fn unreadable(&self) -> &[Unreadable] {
        &self.unreadable
    }

    /// The artists of the albums, with everything on those albums.
    ///
    /// Artists are sorted by name, and what doesn't name one comes last.
    #[must_use]
    pub fn album_artists(&self) -> Vec<Artist> {
        self.artists(|_, album| vec![album.artist.as_deref()])
    }

    /// The artists of the tracks, with only the tracks they're on.
    ///
    /// Guests count too, if the file has a tag with one name per value. Other
    /// names stay whole, because `Simon & Garfunkel` isn't two artists. They're
    /// sorted like [`album_artists`](Self::album_artists).
    #[must_use]
    pub fn track_artists(&self) -> Vec<Artist> {
        self.artists(|track, _| {
            let tags = &track.track.tags;
            let mut names: Vec<_> = tags.all(Key::Artists).map(Some).collect();
            if names.is_empty() {
                names.push(tags.first(Key::Artist));
            }
            names
        })
    }

    /// Groups tracks by the names that `names_of` finds for them.
    fn artists<'a>(
        &'a self,
        names_of: impl Fn(&'a LibraryTrack, &'a Album) -> Vec<Option<&'a str>>,
    ) -> Vec<Artist> {
        let mut artists: HashMap<Option<String>, Artist> = HashMap::new();
        // Tracks have no reliable sort name, but their artist's albums might.
        let mut sort_names: HashMap<String, String> = HashMap::new();

        for (position, track) in self.tracks.iter().enumerate() {
            let album = &self.albums[track.album];
            let sort_name = track.track.tags.first(Key::AlbumArtistSort);
            if let (Some(name), Some(sort_name)) = (&album.artist, sort_name) {
                sort_names
                    .entry(fold(name))
                    .or_insert_with(|| fold(sort_name));
            }
            for name in names_of(track, album) {
                let artist = artists.entry(name.map(fold)).or_insert_with(|| Artist {
                    name: name.map(str::to_owned),
                    albums: Vec::new(),
                    tracks: Vec::new(),
                });
                if artist.albums.last() != Some(&track.album) {
                    artist.albums.push(track.album);
                }
                // The same name can be there twice.
                if artist.tracks.last() != Some(&position) {
                    artist.tracks.push(position);
                }
            }
        }

        let mut artists: Vec<_> = artists.into_iter().collect();
        artists.sort_by_cached_key(|(name, _)| {
            let sort_name = name
                .as_ref()
                .map(|name| sort_names.get(name).unwrap_or(name));
            (MissingLast(sort_name.cloned()), name.clone())
        });
        artists.into_iter().map(|(_, artist)| artist).collect()
    }

    /// Where an album's cover could be, with the best place first. The others
    /// are for when that one is damaged.
    #[must_use]
    pub fn cover_sources(&self, album: &Album) -> Vec<CoverSource> {
        let has_picture = |track: &&LibraryTrack| track.track.audio.has_picture;
        let embedded = self.tracks[album.tracks.clone()].iter().find(has_picture);
        let files = album.covers.iter().cloned().map(CoverSource::File);
        files
            .chain(embedded.map(|track| CoverSource::Embedded(track.track.path.clone())))
            .collect()
    }

    /// Sorts positions in [`albums`](Self::albums).
    pub fn sort_albums(&self, positions: &mut [usize], order: AlbumOrder) {
        let album = |position: usize| &self.albums[position];
        match order {
            AlbumOrder::Artist => positions.sort_unstable(),
            AlbumOrder::Title => positions.sort_by_cached_key(|&position| {
                let title = album(position).title.as_deref();
                (MissingLast(title.map(fold)), position)
            }),
            AlbumOrder::Year => positions.sort_unstable_by_key(|&position| {
                (MissingLast(album(position).year.map(Reverse)), position)
            }),
        }
    }

    /// How long an album is.
    #[must_use]
    pub fn duration(&self, album: &Album) -> Duration {
        let tracks = &self.tracks[album.tracks.clone()];
        tracks.iter().map(|track| track.track.audio.duration).sum()
    }

    /// The audio of an album's first track, if all the others have the same codec,
    /// sample rate and bit depth.
    #[must_use]
    pub fn shared_format(&self, album: &Album) -> Option<&Audio> {
        let format = |audio: &Audio| (audio.codec, audio.sample_rate, audio.bit_depth);
        let mut audio = self.tracks[album.tracks.clone()]
            .iter()
            .map(|track| &track.track.audio);
        let first = audio.next()?;
        audio
            .all(|other| format(other) == format(first))
            .then_some(first)
    }

    /// The tags of an album's tracks, as names and values. There's no value if
    /// the tracks don't all have the same one. Several values are on their own
    /// lines.
    #[must_use]
    pub fn shared_tags(&self, album: &Album) -> Vec<(String, Option<String>)> {
        let mut shared: Vec<(String, Option<String>)> = Vec::new();
        for (index, track) in self.tracks[album.tracks.clone()].iter().enumerate() {
            let mut tags: Vec<(String, String)> = Vec::new();
            for entry in track.track.tags.entries() {
                let Entry::Field { name, value } = entry else {
                    continue;
                };
                let name = name.to_ascii_uppercase();
                match tags.iter_mut().find(|(known, _)| *known == name) {
                    Some((_, values)) => {
                        values.push('\n');
                        values.push_str(value);
                    }
                    None => tags.push((name, value.clone())),
                }
            }
            for (name, value) in &mut shared {
                let own = tags.iter().position(|(known, _)| known == name);
                let own = own.map(|position| tags.remove(position).1);
                if own != *value {
                    *value = None;
                }
            }
            // Whatever is left wasn't in any of the earlier tracks.
            let new = tags.into_iter();
            shared.extend(new.map(|(name, value)| (name, (index == 0).then_some(value))));
        }
        shared
    }

    /// The kinds of problems that an album has, and how many of its tracks have
    /// each. A problem with the album counts for all of them.
    #[must_use]
    pub fn problem_kinds(&self, album: &Album) -> Vec<(ProblemKind, usize)> {
        let tracks = &self.tracks[album.tracks.clone()];
        let affected = |&kind: &ProblemKind| {
            let count = if has_kind(&album.problems, kind) {
                tracks.len()
            } else {
                let has_it = |track: &&LibraryTrack| has_kind(&track.problems, kind);
                tracks.iter().filter(has_it).count()
            };
            (count > 0).then_some((kind, count))
        };
        ProblemKind::ALL.iter().filter_map(affected).collect()
    }

    /// The problems of an album and its tracks as text, like `no cover, no
    /// lyrics (3)`. The number is missing if it's all tracks.
    #[must_use]
    pub fn describe_problems(&self, album: &Album) -> String {
        let mut counted: Vec<(Problem, usize)> = Vec::new();
        for track in &self.tracks[album.tracks.clone()] {
            for &problem in &track.problems {
                match counted.iter_mut().find(|(known, _)| *known == problem) {
                    Some((_, count)) => *count += 1,
                    None => counted.push((problem, 1)),
                }
            }
        }
        let of_tracks = counted.into_iter().map(|(problem, count)| {
            if count == album.tracks.len() {
                problem.to_string()
            } else {
                format!("{problem} ({count})")
            }
        });
        let of_album = album.problems.iter().map(Problem::to_string);
        of_album.chain(of_tracks).collect::<Vec<_>>().join(", ")
    }

    /// Everything that matches `filter`, in the library's order.
    #[must_use]
    pub fn find(&self, filter: Filter<'_>) -> Matches {
        let text = fold(filter.text);
        let words: Vec<&str> = text.split_whitespace().collect();
        let mut matches = Matches::default();

        for (index, track) in self.tracks.iter().enumerate() {
            let has_problem = filter.problem.is_none_or(|kind| {
                let album = &self.albums[track.album];
                has_kind(&track.problems, kind) || has_kind(&album.problems, kind)
            });
            if has_problem && words.iter().all(|word| track.search_text.contains(word)) {
                matches.tracks.push(index);
                if matches.albums.last() != Some(&track.album) {
                    matches.albums.push(track.album);
                }
            }
        }

        if matches!(filter.problem, None | Some(ProblemKind::Unreadable)) {
            for (index, file) in self.unreadable.iter().enumerate() {
                let path = fold(&file.path.to_string_lossy());
                if words.iter().all(|word| path.contains(word)) {
                    matches.unreadable.push(index);
                }
            }
        }
        matches
    }

    /// How many things have a problem of this kind: albums for
    /// [`Cover`](ProblemKind::Cover), otherwise files.
    #[must_use]
    pub fn count(&self, kind: ProblemKind) -> usize {
        match kind {
            ProblemKind::Unreadable => self.unreadable.len(),
            ProblemKind::Cover => {
                let affected = |album: &&Album| has_kind(&album.problems, kind);
                self.albums.iter().filter(affected).count()
            }
            _ => {
                let affected = |track: &&LibraryTrack| has_kind(&track.problems, kind);
                self.tracks.iter().filter(affected).count()
            }
        }
    }
}

fn has_kind(problems: &[Problem], kind: ProblemKind) -> bool {
    problems.iter().any(|problem| problem.kind() == kind)
}

/// What identifies an album within its folder.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Identity {
    MusicBrainz(String),
    Name(Name),
}

/// Folded album title and album artist. Blank if missing.
type Name = (String, String);

/// Puts tracks from the same album together.
///
/// The folder is part of an album's identity, so two copies of the same album
/// stay visible as two albums.
fn group(tracks: Vec<Track>) -> Vec<(PathBuf, Vec<Track>)> {
    let tracks: Vec<_> = tracks
        .into_iter()
        .map(|track| {
            let part = |key| fold(track.tags.first(key).unwrap_or_default());
            let name: Name = (part(Key::Album), part(Key::AlbumArtist));
            let id = album_id(&track);
            (album_folder(&track.path), name, id, track)
        })
        .collect();

    // A track that lost its ID shouldn't leave its album. It joins the one with
    // the same name, unless that could be more than one.
    let mut ids_by_name: BTreeMap<(PathBuf, Name), BTreeSet<String>> = BTreeMap::new();
    for (folder, name, id, _) in &tracks {
        if let Some(id) = id {
            let key = (folder.clone(), name.clone());
            ids_by_name.entry(key).or_default().insert(id.clone());
        }
    }

    let mut groups: BTreeMap<(PathBuf, Identity), Vec<Track>> = BTreeMap::new();
    for (folder, name, id, track) in tracks {
        let key = (folder, name);
        let id = id.or_else(|| {
            let ids = ids_by_name.get(&key)?;
            (ids.len() == 1).then(|| ids.first().cloned())?
        });
        let (folder, name) = key;
        let identity = id.map_or(Identity::Name(name), Identity::MusicBrainz);
        groups.entry((folder, identity)).or_default().push(track);
    }
    groups
        .into_iter()
        .map(|((folder, _), tracks)| (folder, tracks))
        .collect()
}

fn album_id(track: &Track) -> Option<String> {
    let id = track.tags.first(Key::AlbumId)?;
    Some(id.to_ascii_lowercase())
}

/// The folder a track's album is in, looking past folders like `Disc 2`.
fn album_folder(track: &Path) -> PathBuf {
    let folder = track.parent().unwrap_or(Path::new(""));
    let is_disc = folder
        .file_name()
        .is_some_and(|name| is_disc_folder(&name.to_string_lossy()));
    match folder.parent() {
        Some(parent) if is_disc => parent.to_owned(),
        _ => folder.to_owned(),
    }
}

/// Fills in what the tracks say about their album.
fn describe(folder: PathBuf, tracks: &[Track]) -> Album {
    let first = |key| tracks.iter().find_map(|track| track.tags.first(key));
    let shared_artist = || {
        let artist = tracks.first()?.tags.first(Key::Artist)?;
        tracks
            .iter()
            .all(|track| track.tags.first(Key::Artist) == Some(artist))
            .then_some(artist)
    };
    let year = |key| first(key)?.get(..4)?.parse().ok();

    Album {
        title: first(Key::Album).map(str::to_owned),
        artist: first(Key::AlbumArtist)
            .or_else(shared_artist)
            .map(str::to_owned),
        year: year(Key::OriginalDate).or_else(|| year(Key::Date)),
        musicbrainz_id: tracks.iter().find_map(album_id),
        folder,
        covers: Vec::new(),
        problems: Vec::new(),
        tracks: 0..0,
    }
}

/// By artist, then year, then title. The folder settles ties.
fn album_order(album: &Album, tracks: &[Track]) -> impl Ord + use<> {
    let sort_name = tracks
        .iter()
        .find_map(|track| track.tags.first(Key::AlbumArtistSort))
        .or(album.artist.as_deref());
    (
        MissingLast(sort_name.map(fold)),
        MissingLast(album.year),
        MissingLast(album.title.as_deref().map(fold)),
        album.folder.clone(),
        album.musicbrainz_id.clone(),
    )
}

/// By disc, then number. The path settles ties.
fn track_order(track: &Track) -> impl Ord + use<> {
    (
        // Albums with one disc often don't number it.
        track.tags.number(Key::DiscNumber).unwrap_or(1),
        MissingLast(track.tags.number(Key::TrackNumber)),
        track.path.clone(),
    )
}

/// Sorts `None` after everything else, where `Option` would sort it first.
#[derive(PartialEq, Eq)]
struct MissingLast<T>(Option<T>);

impl<T: Ord> Ord for MissingLast<T> {
    fn cmp(&self, other: &Self) -> Ordering {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => a.cmp(b),
            (a, b) => a.is_none().cmp(&b.is_none()),
        }
    }
}

impl<T: Ord> PartialOrd for MissingLast<T> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn search_text(track: &Track) -> String {
    let mut text = String::new();
    for key in [
        Key::Title,
        Key::Artist,
        Key::Artists,
        Key::Album,
        Key::AlbumArtist,
    ] {
        for value in track.tags.all(key) {
            text.push_str(&fold(value));
            text.push('\n');
        }
    }
    text.shrink_to_fit();
    text
}

/// Finds the files that belong to a track or an album.
struct Nearby {
    /// By folder.
    covers: HashMap<PathBuf, Vec<PathBuf>>,
    /// By path without extension.
    lyrics: HashMap<PathBuf, Vec<PathBuf>>,
}

impl Nearby {
    fn new(mut files: Vec<PathBuf>) -> Self {
        files.sort();
        let mut nearby = Self {
            covers: HashMap::new(),
            lyrics: HashMap::new(),
        };
        for file in files {
            if is_cover(&file) {
                let folder = file.parent().unwrap_or(Path::new("")).to_owned();
                nearby.covers.entry(folder).or_default().push(file);
            } else if matches!(FileKind::of(&file), FileKind::SyncedLyrics | FileKind::Text) {
                let name = file.with_extension("");
                nearby.lyrics.entry(name).or_default().push(file);
            }
        }
        nearby
    }

    /// Covers beside the tracks, or in the folder around the discs.
    fn covers(&self, album: &Path, tracks: &[Track]) -> Vec<PathBuf> {
        let folders: BTreeSet<&Path> = tracks
            .iter()
            .filter_map(|track| track.path.parent())
            .chain([album])
            .collect();
        folders
            .into_iter()
            .filter_map(|folder| self.covers.get(folder))
            .flatten()
            .cloned()
            .collect()
    }

    /// All lyrics files for a track. There can be both an `.lrc` and a `.txt`.
    fn lyrics(&self, track: &Path) -> Vec<PathBuf> {
        self.lyrics
            .get(&track.with_extension(""))
            .cloned()
            .unwrap_or_default()
    }
}
