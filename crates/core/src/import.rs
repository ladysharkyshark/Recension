//! Where the files of a new album go.
//!
//! [`plan`] decides about one album at a time. It never proposes to replace a file,
//! except for those of an album that someone wants to replace.

use std::collections::{BTreeSet, HashMap};
use std::ffi::OsStr;
use std::fmt;
use std::path::{Path, PathBuf};

use crate::library::{Album, Library};
use crate::names::{MissingVariable, Naming, album_folder, comparable};
use crate::tags::{Key, Tags};
use crate::text::{count, fold, printable};
use crate::track::{Audio, Codec, Conversion};

/// An album from outside of the library.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NewAlbum {
    /// The songs, in order.
    pub songs: Vec<NewSong>,
    /// The extension for its cover, like `jpg`, if it has one.
    pub cover: Option<&'static str>,
}

/// A song from outside of the library.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewSong {
    /// Where it is.
    pub source: PathBuf,
    /// What's known about its sound.
    pub audio: Audio,
    /// The tags it will have, including the lyrics.
    pub tags: Tags,
}

/// What someone decided about an album.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Answers {
    /// What to do if the library has it already.
    pub duplicate: Option<OnDuplicate>,
    /// Which folder to use for its artist, if there's more than one name for it.
    pub artist_folder: Option<String>,
}

/// What to do with an album that's already in the library.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnDuplicate {
    /// Don't import it.
    Skip,
    /// Give the new one another folder.
    KeepBoth,
    /// Move the old one to the trash.
    Replace,
}

/// What would happen to an album.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// Its folder, relative to the library's.
    pub folder: PathBuf,
    /// The new files.
    pub files: Vec<NewFile>,
    /// Files in the library that make space for them.
    pub replaced: Vec<PathBuf>,
    /// What someone has to decide first.
    pub questions: Vec<Question>,
    /// What makes the import impossible.
    pub problems: Vec<Problem>,
    /// What's good to know.
    pub notes: Vec<Note>,
}

/// A file that the library doesn't have yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewFile {
    /// Where it goes, relative to the library's folder.
    pub path: PathBuf,
    /// What's in it.
    pub content: Content,
}

/// What a new file is made from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Content {
    /// The song at this position in [`NewAlbum::songs`].
    Song(usize, Option<Conversion>),
    /// The lyrics of that song.
    Lyrics(usize),
    /// The cover.
    Cover,
}

/// Something that only a person can decide.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Question {
    /// These albums in the library seem to be the same one. They're positions in
    /// [`Library::albums`].
    Duplicate(Vec<usize>),
    /// The artist already has folders with other names.
    ArtistFolder {
        /// The name that this album would give it.
        new: String,
        /// The names of the others.
        existing: Vec<String>,
    },
}

/// Why an album can't be imported.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// A song can't be named.
    NoName(PathBuf, MissingVariable),
    /// Two songs would get the same name.
    SameName(PathBuf, PathBuf),
    /// There's already another file with this name in the library.
    Taken(PathBuf),
    /// We can't read or tag this kind of file.
    Unsupported(PathBuf, Codec),
}

/// Something that isn't as usual, but fine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Note {
    /// The name is too long for the file system, so its end is missing.
    Shortened(PathBuf),
    /// This keeps an unusual sample rate, because it can't be divided evenly.
    UnusualRate(PathBuf, u32),
    /// This many songs get a checksum of their sound, because they have none.
    NewChecksums(usize),
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let show = |path: &Path| printable(&path.to_string_lossy());
        match self {
            Self::NoName(song, missing) => write!(f, "{}: {missing}", show(song)),
            Self::SameName(a, b) => {
                write!(f, "{} and {} would get the same name", show(a), show(b))
            }
            Self::Taken(path) => write!(f, "the library already has {}", show(path)),
            Self::Unsupported(song, codec) => {
                write!(f, "{}: {codec} files aren't supported", show(song))
            }
        }
    }
}

impl fmt::Display for Note {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let show = |path: &Path| printable(&path.to_string_lossy());
        match self {
            Self::Shortened(path) => write!(f, "shortened a long name: {}", show(path)),
            Self::UnusualRate(song, rate) => write!(
                f,
                "{} stays at {} kHz",
                show(song),
                f64::from(*rate) / 1000.0
            ),
            Self::NewChecksums(songs) => {
                let songs = count(*songs, "song");
                write!(f, "adds the audio checksum that {songs} lacked")
            }
        }
    }
}

impl Question {
    /// Whether someone has decided already.
    #[must_use]
    pub fn is_answered(&self, answers: &Answers) -> bool {
        match self {
            Self::Duplicate(_) => answers.duplicate.is_some(),
            Self::ArtistFolder { new, existing } => answers
                .artist_folder
                .as_ref()
                .is_some_and(|choice| choice == new || existing.contains(choice)),
        }
    }
}

/// Everything that's in the library already.
#[derive(Clone, Debug)]
pub struct Present<'a> {
    library: &'a Library,
    /// All files, by what makes them the same on phones.
    files: HashMap<Vec<u8>, PathBuf>,
}

impl<'a> Present<'a> {
    /// `files` are the paths of everything in there, not only music.
    #[must_use]
    pub fn new(library: &'a Library, files: impl IntoIterator<Item = PathBuf>) -> Self {
        let files = files.into_iter().map(|file| (comparable(&file), file));
        Self {
            library,
            files: files.collect(),
        }
    }

    /// Takes the names for an album, so that the next one can't get them.
    pub fn add(&mut self, plan: &Plan) {
        let files = plan.files.iter().map(|file| file.path.clone());
        self.files
            .extend(files.map(|file| (comparable(&file), file)));
    }
}

/// Decides where the files of an album go.
#[must_use]
pub fn plan(album: &NewAlbum, naming: &Naming, present: &Present<'_>, answers: &Answers) -> Plan {
    let mut plan = Plan::default();
    let songs = &album.songs;
    for song in songs {
        if matches!(
            song.audio.codec,
            Codec::WavPack | Codec::MonkeysAudio | Codec::Dsd | Codec::Musepack
        ) {
            let problem = Problem::Unsupported(song.source.clone(), song.audio.codec);
            plan.problems.push(problem);
        }
        let conversion = song.audio.conversion();
        let rate = conversion.map_or(song.audio.sample_rate, |to| to.sample_rate);
        if song.audio.codec.is_lossless() && !matches!(rate, 44_100 | 48_000) {
            plan.notes
                .push(Note::UnusualRate(song.source.clone(), rate));
        }
        match naming.name(&song.tags) {
            Ok(name) => {
                // `with_extension` would remove whatever comes after a dot.
                let extension = extension(song);
                let mut path = name.path.into_os_string();
                path.push(format!(".{extension}"));
                let path = PathBuf::from(path);
                if name.is_shortened {
                    plan.notes.push(Note::Shortened(path.clone()));
                }
                plan.files.push(NewFile {
                    path,
                    content: Content::Song(plan.files.len(), conversion),
                });
            }
            Err(missing) => {
                let problem = Problem::NoName(song.source.clone(), missing);
                plan.problems.push(problem);
            }
        }
    }
    if plan.files.len() < songs.len() || songs.is_empty() {
        return plan;
    }
    // Converted songs always get one.
    let lacks_md5 = |song: &&NewSong| {
        let audio = &song.audio;
        audio.codec == Codec::Flac && audio.md5.is_none() && audio.conversion().is_none()
    };
    let new = songs.iter().filter(lacks_md5).count();
    if new > 0 {
        plan.notes.push(Note::NewChecksums(new));
    }

    choose_artist_folder(&mut plan, songs, present, answers);
    plan.folder = album_folder(plan.files.iter().map(|file| file.path.as_path()));
    let duplicates = duplicates(songs, present.library);
    if !duplicates.is_empty() {
        match answers.duplicate {
            Some(OnDuplicate::KeepBoth) => rename_folder(&mut plan, songs, present),
            Some(OnDuplicate::Replace) => {
                plan.replaced = duplicates
                    .iter()
                    .flat_map(|&album| files_of(present.library, &present.library.albums()[album]))
                    .collect();
            }
            Some(OnDuplicate::Skip) | None => {}
        }
        plan.questions.push(Question::Duplicate(duplicates));
    }
    add_companions(&mut plan, album);
    check_names(&mut plan, songs, present);
    plan
}

fn extension(song: &NewSong) -> String {
    if song.audio.conversion().is_some() {
        return "flac".to_owned();
    }
    let extension = song.source.extension().and_then(OsStr::to_str);
    extension.unwrap_or_default().to_ascii_lowercase()
}

/// Finds the folders that the artist already has. If their names differ from the new
/// one, someone has to choose.
fn choose_artist_folder(
    plan: &mut Plan,
    songs: &[NewSong],
    present: &Present<'_>,
    answers: &Answers,
) {
    let first = |path: &Path| {
        let mut parts = path.iter();
        let first = parts.next()?.to_str()?.to_owned();
        // Something else has to be inside of it.
        parts.next().is_some().then_some(first)
    };
    let mut new = plan.files.iter().map(|file| first(&file.path));
    let Some(Some(new)) = new.next().filter(|name| new.all(|other| other == *name)) else {
        return;
    };
    let name = songs[0].tags.first(Key::AlbumArtist).map(fold);
    let ids = |tags: &Tags| -> Vec<String> {
        tags.named("MUSICBRAINZ_ALBUMARTISTID")
            .map(str::to_ascii_lowercase)
            .collect()
    };
    let id = ids(&songs[0].tags);
    let mut existing = BTreeSet::new();
    for album in present.library.albums() {
        let tracks = &present.library.tracks()[album.tracks.clone()];
        let track = &tracks[0].track;
        let is_same = !id.is_empty() && ids(&track.tags) == id
            || name.is_some() && album.artist.as_deref().map(fold) == name;
        let Some(folder) = first(&track.path) else {
            continue;
        };
        // On phones, both would be the same folder.
        let looks_same = comparable(Path::new(&folder)) == comparable(Path::new(&new));
        if is_same || looks_same {
            existing.insert(folder);
        }
    }
    if existing.is_empty() || existing.contains(&new) {
        return;
    }
    let existing: Vec<_> = existing.into_iter().collect();
    let choice = answers.artist_folder.as_ref();
    if let Some(choice) = choice.filter(|choice| existing.contains(choice)) {
        for file in &mut plan.files {
            let rest = file.path.iter().skip(1);
            file.path = Path::new(choice).join(rest.collect::<PathBuf>());
        }
    }
    plan.questions
        .push(Question::ArtistFolder { new, existing });
}

/// Albums in the library with the same release ID, or the same artist and title.
fn duplicates(songs: &[NewSong], library: &Library) -> Vec<usize> {
    let tags = &songs[0].tags;
    let id = tags.first(Key::AlbumId).map(str::to_ascii_lowercase);
    let title = tags.first(Key::Album).map(fold);
    let artist = tags
        .first(Key::AlbumArtist)
        .or_else(|| tags.first(Key::Artist))
        .map(fold);
    let is_same = |album: &Album| {
        let own_id = album.musicbrainz_id.as_deref().map(str::to_ascii_lowercase);
        id.is_some() && own_id == id
            || title.is_some()
                && album.title.as_deref().map(fold) == title
                && album.artist.as_deref().map(fold) == artist
    };
    let albums = library.albums().iter().enumerate();
    let same = albums.filter(|(_, album)| is_same(album));
    same.map(|(position, _)| position).collect()
}

/// The music, lyrics and covers of an album in the library. Anything else in its
/// folders could be from someone else.
fn files_of(library: &Library, album: &Album) -> Vec<PathBuf> {
    let tracks = library.tracks()[album.tracks.clone()].iter();
    let songs = tracks.flat_map(|track| [&track.track.path].into_iter().chain(&track.lyrics));
    let mut files: Vec<_> = songs.chain(&album.covers).cloned().collect();
    files.sort();
    files.dedup();
    files
}

/// Gives the album another folder if its own is already there, like `(1993) Souvlaki
/// [2005 CD]`.
fn rename_folder(plan: &mut Plan, songs: &[NewSong], present: &Present<'_>) {
    let Some(name) = plan.folder.file_name().and_then(OsStr::to_str) else {
        return;
    };
    let tags = &songs[0].tags;
    let year = tags.first(Key::Date).and_then(|date| date.get(..4));
    let edition = [year, tags.first(Key::Media)].into_iter().flatten();
    let edition = edition.collect::<Vec<_>>().join(" ");
    let edition = printable(&edition).replace(['/', '"'], "");
    let suffixes = (!edition.is_empty()).then_some(edition).into_iter();
    let mut suffixes = suffixes.chain((2..).map(|number: u32| number.to_string()));
    let is_free = |folder: &Path| {
        let folder = comparable(folder);
        let is_inside = |file: &[u8]| {
            let rest = file.strip_prefix(folder.as_slice());
            rest.is_some_and(|rest| rest.starts_with(b"/"))
        };
        !present.files.keys().any(|file| is_inside(file))
    };
    if is_free(&plan.folder) {
        return;
    }
    let folder = suffixes.find_map(|suffix| {
        let end = format!(" [{suffix}]");
        let start = &name[..name.floor_char_boundary(240_usize.saturating_sub(end.len()))];
        let folder = plan.folder.with_file_name(format!("{start}{end}"));
        is_free(&folder).then_some(folder)
    });
    let folder = folder.expect("there are more numbers than albums");
    for file in &mut plan.files {
        if let Ok(rest) = file.path.strip_prefix(&plan.folder) {
            file.path = folder.join(rest);
        }
    }
    plan.folder = folder;
}

/// Adds the lyrics next to the songs, and the cover.
fn add_companions(plan: &mut Plan, album: &NewAlbum) {
    let mut files = Vec::new();
    for (song, file) in album.songs.iter().zip(&plan.files) {
        files.push(file.clone());
        if let (Some(lyrics), Content::Song(number, _)) =
            (song.tags.first(Key::Lyrics), file.content)
        {
            let is_synced = crate::lyrics::has_timestamps(lyrics);
            files.push(NewFile {
                path: file
                    .path
                    .with_extension(if is_synced { "lrc" } else { "txt" }),
                content: Content::Lyrics(number),
            });
        }
    }
    if let Some(extension) = album.cover {
        files.push(NewFile {
            path: plan.folder.join(format!("cover.{extension}")),
            content: Content::Cover,
        });
    }
    plan.files = files;
}

/// Makes sure that no file replaces another one.
fn check_names(plan: &mut Plan, songs: &[NewSong], present: &Present<'_>) {
    let mut names: HashMap<Vec<u8>, usize> = HashMap::new();
    for file in &plan.files {
        // Songs with different extensions still share their lyrics files.
        let (key, song) = match file.content {
            Content::Song(song, _) => (comparable(&file.path.with_extension("")), song),
            Content::Lyrics(_) | Content::Cover => continue,
        };
        if let Some(other) = names.insert(key, song) {
            plan.problems.push(Problem::SameName(
                songs[other].source.clone(),
                songs[song].source.clone(),
            ));
        }
    }
    for file in &plan.files {
        if let Some(taken) = present.files.get(&comparable(&file.path))
            && !plan.replaced.contains(taken)
        {
            plan.problems.push(Problem::Taken(taken.clone()));
        }
    }
}
