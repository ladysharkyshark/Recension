//! One album on its way into the library, and everything that someone can decide about
//! it. Nothing in here reads files or uses the network.

use std::collections::BTreeSet;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use recension_core::import::{self, Answers, NewAlbum, NewSong};
use recension_core::tags::{Key, Tags};
use recension_core::track::{Audio, Codec};
use recension_index::Stamp;
use recension_match::compare::Place;
use recension_match::pick::{Candidate, Verdict};
use recension_match::tags::{Change, Field, apply, changes, fields};
use recension_match::{Credits, Files, Matches};

/// These tags are about the whole album, so songs that aren't on the release get them
/// too. Otherwise they'd end up in another folder.
const ALBUM_TAGS: &[&str] = &[
    "ALBUM",
    "ALBUMARTIST",
    "ALBUMARTISTS",
    "ALBUMARTISTSORT",
    "BARCODE",
    "CATALOGNUMBER",
    "DATE",
    "DISCTOTAL",
    "LABEL",
    "MUSICBRAINZ_ALBUMARTISTID",
    "MUSICBRAINZ_ALBUMID",
    "MUSICBRAINZ_RELEASEGROUPID",
    "ORIGINALDATE",
    "ORIGINALYEAR",
    "RELEASECOUNTRY",
    "RELEASESTATUS",
    "RELEASETYPE",
    "TOTALDISCS",
];

/// An album outside of the library.
#[derive(Clone, Debug, PartialEq)]
pub struct Album {
    /// Its folder.
    pub folder: PathBuf,
    /// Its songs, in order.
    pub songs: Vec<Song>,
    /// What its files say.
    pub files: Files,
    /// The releases it could be.
    pub matches: Matches,
    /// Which of them it is. Without one, it keeps its own tags.
    pub release: Option<usize>,
    /// Whether someone has confirmed that.
    pub is_confirmed: bool,
    /// Who made the songs, and their genres.
    pub credits: Credits,
    /// The cover, if there is one.
    pub cover: Option<Cover>,
    /// What's wrong with its files, one line each.
    pub warnings: Vec<String>,
    /// What we couldn't find out online, one line each. It doesn't mean that there's
    /// nothing.
    pub unanswered: Vec<String>,
    /// Tags that shouldn't change, by the position of the song.
    pub kept: BTreeSet<(usize, &'static str)>,
    /// What someone decided about its place in the library.
    pub answers: Answers,
    /// Whether to leave this one out.
    pub is_skipped: bool,
}

/// A song outside of the library.
#[derive(Clone, Debug, PartialEq)]
pub struct Song {
    /// Where it is.
    pub path: PathBuf,
    /// Its state when it was read.
    pub stamp: Stamp,
    /// What it says about its sound.
    pub audio: Audio,
    /// Its own tags.
    pub tags: Tags,
    /// The files with lyrics next to it.
    pub lyrics_files: Vec<(PathBuf, Stamp)>,
    /// The lyrics it gets.
    pub lyrics: Lyrics,
}

/// The lyrics that a song gets.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Lyrics {
    /// There are none.
    #[default]
    None,
    /// They came with the song.
    Own(String),
    /// Someone else has written them down.
    Online(String),
    /// The song came with several versions, and someone has to choose.
    Ask(Vec<String>),
}

/// The cover that an album gets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cover {
    /// The image file.
    pub content: Arc<Vec<u8>>,
    /// The usual extension for it.
    pub extension: &'static str,
    /// Where it's from.
    pub origin: CoverOrigin,
}

/// Where a [`Cover`] is from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CoverOrigin {
    /// This file came with the album.
    File(PathBuf, Stamp),
    /// It's inside of this song.
    Song(PathBuf),
    /// The Cover Art Archive has it for exactly this release.
    Release,
    /// The Cover Art Archive has it for another edition.
    OtherEdition,
}

/// Something that only a person can decide.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Question {
    /// Tracks are missing or extra, or there's no release at all.
    Release(Verdict),
    /// The song at this position has several versions of its lyrics.
    Lyrics(usize),
    /// Something about its place in the library.
    Place(import::Question),
}

impl fmt::Display for Question {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Release(verdict) => write!(f, "which release is it? {verdict}"),
            Self::Lyrics(_) => f.write_str("which lyrics are right?"),
            Self::Place(import::Question::Duplicate(_)) => {
                f.write_str("it's already in the library")
            }
            Self::Place(import::Question::ArtistFolder { .. }) => {
                f.write_str("the artist already has a folder with another name")
            }
        }
    }
}

impl Lyrics {
    /// The text, unless there's none or it's undecided.
    #[must_use]
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Own(text) | Self::Online(text) => Some(text),
            Self::None | Self::Ask(_) => None,
        }
    }
}

impl Album {
    /// The release that it gets its tags from.
    #[must_use]
    pub fn candidate(&self) -> Option<&Candidate> {
        self.matches.candidates.get(self.release?)
    }

    /// The title it will have, or the name of its folder.
    #[must_use]
    pub fn title(&self) -> String {
        let release = self.candidate().map(|candidate| &candidate.release.title);
        let title = release.or(self.files.title.as_ref()).cloned();
        title.unwrap_or_else(|| self.folder.display().to_string())
    }

    /// Replaces the releases it could be, and picks the first one.
    ///
    /// Afterwards, its [`credits`](Self::credits) and maybe its cover and lyrics are
    /// about another release. See [`Import::details`](super::Import::details).
    pub fn set_matches(&mut self, matches: Matches) {
        let is_match = matches.verdict != Verdict::NoMatch && !matches.candidates.is_empty();
        self.release = is_match.then_some(0);
        self.matches = matches;
        self.is_confirmed = false;
        self.credits = Credits::default();
    }

    /// Confirms that it's this one of the releases, or none of them. The note at
    /// [`set_matches`](Self::set_matches) also counts for this.
    pub fn choose(&mut self, release: Option<usize>) {
        if self.release != release {
            self.credits = Credits::default();
        }
        self.release = release;
        self.is_confirmed = true;
    }

    /// What the release says about the song at this position.
    fn fields(&self, song: usize) -> Vec<Field> {
        let Some(candidate) = self.candidate() else {
            // Without this one, albums can't be named. It's the artist of all songs.
            let has_artist = self.songs[song].tags.first(Key::AlbumArtist).is_some();
            let artist = self.files.artist.iter().filter(|_| !has_artist);
            let field = artist.map(|artist| Field {
                name: "ALBUMARTIST",
                values: vec![artist.clone()],
            });
            return field.collect();
        };
        let mut pairs = candidate.comparison.pairs.iter();
        let place = pairs.find(|pair| pair.song == song).map(|pair| pair.track);
        if let Some(place) = place {
            return fields(&candidate.release, &self.credits, place);
        }
        let first = Place { disc: 0, track: 0 };
        let has_tracks = candidate
            .release
            .discs
            .first()
            .is_some_and(|disc| !disc.tracks.is_empty());
        let mut fields = if has_tracks {
            fields(&candidate.release, &self.credits, first)
        } else {
            Vec::new()
        };
        fields.retain(|field| ALBUM_TAGS.contains(&field.name));
        fields
    }

    /// What would change in the tags of the song at this position, including those in
    /// [`kept`](Self::kept). Lyrics aren't among them.
    #[must_use]
    pub fn changes(&self, song: usize) -> Vec<Change> {
        let mut fields = self.fields(song);
        fields.retain(|field| can_store(self.songs[song].audio.codec, field.name));
        changes(&self.songs[song].tags, &fields)
    }

    /// All [`changes`](Self::changes): those that every song has in common, and the
    /// others of each song.
    #[must_use]
    pub fn all_changes(&self) -> (Vec<Change>, Vec<Vec<Change>>) {
        let songs = 0..self.songs.len();
        let mut songs: Vec<_> = songs.map(|song| self.changes(song)).collect();
        let mut shared = songs.first().cloned().unwrap_or_default();
        shared.retain(|change| songs.iter().all(|song| song.contains(change)));
        for song in &mut songs {
            song.retain(|change| !shared.contains(change));
        }
        (shared, songs)
    }

    /// The tags that the song at this position will have.
    #[must_use]
    pub fn tags(&self, song: usize) -> Tags {
        let Song {
            audio,
            tags,
            lyrics,
            ..
        } = &self.songs[song];
        let mut tags = tags.clone();
        apply(&mut tags, &self.fields(song), |name| {
            let mut kept = self.kept.iter();
            !can_store(audio.codec, name) || kept.any(|&kept| kept == (song, name))
        });
        for name in Key::Lyrics.names() {
            tags.set(*name, [""; 0]);
        }
        if let Some(text) = lyrics.text() {
            tags.set(Key::Lyrics.names()[0], [text]);
        }
        tags
    }

    /// What someone has to decide, except about its place in the library.
    #[must_use]
    pub fn questions(&self) -> Vec<Question> {
        let verdict = self.matches.verdict;
        // The others are only worth a look.
        let is_open = matches!(verdict, Verdict::Confirm | Verdict::NoMatch);
        let release = is_open && !self.is_confirmed;
        let songs = self.songs.iter().enumerate();
        let lyrics = songs
            .filter(|(_, song)| matches!(song.lyrics, Lyrics::Ask(_)))
            .map(|(song, _)| Question::Lyrics(song));
        let release = release.then_some(Question::Release(verdict));
        release.into_iter().chain(lyrics).collect()
    }

    /// What it will be like in the library.
    #[must_use]
    pub fn finished(&self) -> NewAlbum {
        let songs = self.songs.iter().enumerate();
        let songs = songs.map(|(position, song)| NewSong {
            source: song.path.clone(),
            audio: song.audio.clone(),
            tags: self.tags(position),
        });
        NewAlbum {
            songs: songs.collect(),
            cover: self.cover.as_ref().map(|cover| cover.extension),
        }
    }

    /// The files that the new ones are made from.
    #[must_use]
    pub fn originals(&self) -> Vec<(PathBuf, Stamp)> {
        let songs = self.songs.iter().flat_map(|song| {
            let own = (song.path.clone(), song.stamp);
            [own].into_iter().chain(song.lyrics_files.iter().cloned())
        });
        let cover = self.cover.iter().filter_map(|cover| match &cover.origin {
            CoverOrigin::File(path, stamp) => Some((path.clone(), *stamp)),
            _ => None,
        });
        songs.chain(cover).collect()
    }
}

/// MP3 and MP4 files have one place for a number and its total, which goes by another
/// name.
fn can_store(codec: Codec, name: &str) -> bool {
    !(matches!(codec, Codec::Mp3 | Codec::Aac) && matches!(name, "TOTALTRACKS" | "TOTALDISCS"))
}
