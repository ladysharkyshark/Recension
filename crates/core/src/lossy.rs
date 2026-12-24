//! What has to change in the lossy copy.
//!
//! The lossy copy is a smaller version of the library for a phone. [`plan`]
//! compares the library with the copy and with what we [made](Made) before, and
//! lists what to do. It changes nothing itself.
//!
//! The rule behind everything is that a file is only replaced or removed if we
//! know what it is. We may delete what we encoded, because we can make it again.
//! Everything else goes to the trash.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::hash::Hasher;
use std::path::{Path, PathBuf};

use siphasher::sip128::{Hasher128, SipHasher13};
use unicode_normalization::UnicodeNormalization;

use crate::file::{FileKind, Stamp, is_cover};
use crate::library::{Library, LibraryTrack};
use crate::tags::Entry;
use crate::track::{Audio, Codec};

/// Increase this whenever the same source and settings would give a different
/// Opus file than before. All songs are then encoded again.
const SONGS: u8 = 1;

/// Like [`SONGS`], for covers.
const COVERS: u8 = 1;

/// How to make the lossy copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    /// What songs should need on average, in kbit/s for stereo.
    pub bitrate: u16,
}

impl Default for Settings {
    fn default() -> Self {
        Self { bitrate: 96 }
    }
}

/// Everything there is to know for a plan. All paths are relative, either to the
/// library's folder or to the copy's.
#[derive(Clone, Copy, Debug)]
pub struct Situation<'a> {
    /// The library as of the last scan.
    pub library: &'a Library,
    /// All files in the library, including the tracks.
    pub files: &'a HashMap<PathBuf, Stamp>,
    /// Folders in the library that couldn't be read. There may be anything in
    /// there.
    pub unreadable_folders: &'a [PathBuf],
    /// All files in the copy.
    pub copy: &'a HashMap<PathBuf, Stamp>,
    /// What we made before, by its path in the copy.
    pub made: &'a HashMap<PathBuf, Made>,
    /// How to make the copy.
    pub settings: Settings,
}

/// What we remember about a file that we put into the copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Made {
    /// Where it comes from.
    pub origin: Origin,
    /// The file in the copy, right after we made it.
    pub stamp: Stamp,
}

/// Where a file in the copy comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    /// The file in the library.
    pub source: PathBuf,
    /// What we did with it.
    pub method: Method,
    /// Changes whenever the file in the copy has to be made again.
    pub version: Fingerprint,
    /// Like `version`, but stays the same if the source only moves.
    pub identity: Fingerprint,
}

/// How a file gets into the copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Method {
    /// Encode a song to Opus.
    Opus,
    /// Encode a cover to AVIF.
    Avif,
    /// Copy the file as it is.
    Copy,
}

/// Stands for the state of a file and how we treat it. Two that are equal mean
/// the same result.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Fingerprint(pub [u8; 16]);

/// What to do, and what the user should know about it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// Do these in this order. Nothing is removed before everything else is done.
    pub actions: Vec<Action>,
    /// Files in the library that need attention, by path.
    pub notes: Vec<(PathBuf, Note)>,
    /// What we made, but is neither in the copy nor needed anymore. Only our
    /// memory of it has to go.
    pub forget: Vec<PathBuf>,
    /// How many files the copy has now.
    pub files_in_copy: usize,
}

/// One change to the copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// The source has moved, so move the file in the copy as well.
    ///
    /// With [`Method::Copy`], compare the content with the source first. Size and
    /// time alone don't prove that it's the same file.
    Move {
        /// Where it is in the copy.
        from: PathBuf,
        /// Where it goes.
        to: PathBuf,
        /// Where it comes from now.
        origin: Origin,
        /// What to do with a file that is already there.
        existing: Existing,
    },
    /// Make a file.
    Make {
        /// Where it goes in the copy.
        output: PathBuf,
        /// What to make it from.
        origin: Origin,
        /// The picture to put into the song. Other files get none.
        picture: Picture,
        /// What to do with a file that is already there.
        existing: Existing,
    },
    /// Delete a file for good. We encoded it, so nothing is lost.
    Delete(PathBuf),
    /// Move a file to the trash.
    Trash(PathBuf, Leftover),
}

/// What to do with a file that is in the way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Existing {
    /// There is none. If one has appeared since, leave it alone.
    None,
    /// It's ours, so replace it.
    Replace,
    /// We don't know what it is, so move it to the trash first.
    Trash,
}

/// Why a file is in the copy, but nothing in the library matches it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Leftover {
    /// We copied it, and the original is gone. This may be the last one.
    Copied,
    /// We have never seen it, or someone has changed it.
    Unknown,
}

/// The picture inside a song.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Picture {
    /// There is none.
    None,
    /// A small version of the picture in the source.
    Small,
    /// The picture in the source as it is. This is for albums without a cover in
    /// their folder, where nothing else would have the full size.
    Full,
    /// A small version of this cover from the library.
    SmallOf(PathBuf),
}

/// Something about a file in the library that the user should know.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Note {
    /// Several files would get the same name. None of them is copied.
    SameName(PathBuf),
    /// It can't be read, for this reason, so it isn't copied.
    Unreadable(String),
    /// It isn't copied, because we can't convert this sample rate.
    SampleRate(u32),
    /// It isn't copied, because we can't mix this many channels.
    Channels(u8),
    /// It's copied as it is, although it should have been encoded.
    NotEncoded,
}

impl Method {
    /// The name in the copy for a file with this name in the library.
    fn output(self, source: &Path) -> PathBuf {
        match self {
            Self::Opus => source.with_extension("opus"),
            Self::Avif => source.with_extension("avif"),
            Self::Copy => source.to_owned(),
        }
    }
}

impl Action {
    /// A word for it, the file in the copy, and what else there is to say.
    #[must_use]
    pub fn describe(&self) -> (&'static str, &Path, String) {
        match self {
            Self::Move { from, to, .. } => ("move", from, format!("to {}", to.display())),
            Self::Make { output, origin, .. } if origin.method == Method::Copy => {
                ("copy", output, String::new())
            }
            Self::Make { output, .. } => ("encode", output, String::new()),
            Self::Delete(file) => ("delete", file, String::new()),
            Self::Trash(file, reason) => ("trash", file, reason.to_string()),
        }
    }

    /// The file that's in the way and goes to the trash first, if there is one.
    #[must_use]
    pub fn trashes_existing(&self) -> Option<&Path> {
        match self {
            Self::Make {
                output: file,
                existing: Existing::Trash,
                ..
            }
            | Self::Move {
                to: file,
                existing: Existing::Trash,
                ..
            } => Some(file),
            _ => None,
        }
    }

    /// Whether all this does is get rid of a file.
    #[must_use]
    pub const fn is_removal(&self) -> bool {
        matches!(self, Self::Delete(_) | Self::Trash(..))
    }
}

impl Plan {
    /// How many files would disappear from where they are now.
    #[must_use]
    pub fn removals(&self) -> usize {
        self.actions
            .iter()
            .filter(|action| action.is_removal() || action.trashes_existing().is_some())
            .count()
    }

    /// Whether so much would disappear that something may be wrong. Then ask
    /// again.
    #[must_use]
    pub fn removes_a_lot(&self) -> bool {
        self.removals() * 10 > self.files_in_copy
    }
}

/// Like `12 to encode, 3 to copy`. Without any actions, it's empty.
impl fmt::Display for Plan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = |is_counted: fn(&Action) -> bool| {
            self.actions
                .iter()
                .filter(|action| is_counted(action))
                .count()
        };
        let to_encode = count(
            |action| matches!(action, Action::Make { origin, .. } if origin.method != Method::Copy),
        );
        let to_make = count(|action| matches!(action, Action::Make { .. }));
        let to_delete = count(|action| matches!(action, Action::Delete(_)));
        let counts = [
            (to_encode, "to encode"),
            (to_make - to_encode, "to copy"),
            (
                count(|action| matches!(action, Action::Move { .. })),
                "to move",
            ),
            (to_delete, "to delete"),
            (self.removals() - to_delete, "to trash"),
        ];
        let mut separator = "";
        for (count, what) in counts {
            if count > 0 {
                write!(f, "{separator}{count} {what}")?;
                separator = ", ";
            }
        }
        Ok(())
    }
}

impl fmt::Display for Leftover {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Copied => "its original is gone",
            Self::Unknown => "Recension didn't put it there",
        })
    }
}

impl fmt::Display for Note {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SameName(output) => {
                write!(
                    f,
                    "skipped, because several files would become {}",
                    output.display()
                )
            }
            Self::Unreadable(error) => write!(f, "skipped, because it can't be read: {error}"),
            Self::SampleRate(rate) => {
                write!(f, "skipped, because {rate} Hz can't be converted")
            }
            Self::Channels(channels) => {
                write!(f, "skipped, because it has {channels} channels")
            }
            Self::NotEncoded => f.write_str("copied as it is, because it can't be decoded"),
        }
    }
}

/// Why there can't be a plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// This would remove the whole copy, and is most likely a mistake.
    #[error("there are no files in the library")]
    EmptyLibrary,
}

/// What one file from the library should become.
struct Wanted {
    source: PathBuf,
    output: PathBuf,
    /// How to make it, or why it has to be skipped.
    result: Result<(Origin, Picture), Note>,
}

/// Works out how to bring the copy up to date.
///
/// # Errors
///
/// If the library is empty.
pub fn plan(now: &Situation<'_>) -> Result<Plan, Error> {
    if now.files.is_empty() {
        return Err(Error::EmptyLibrary);
    }
    let mut notes = Vec::new();

    // Sorted, so that songs from the same folder are read one after another.
    let mut by_name: BTreeMap<Vec<u8>, Vec<Wanted>> = BTreeMap::new();
    for wanted in want_everything(now, &mut notes) {
        let name = comparable(&wanted.output);
        by_name.entry(name).or_default().push(wanted);
    }

    let mut wanted = BTreeMap::new();
    let mut skipped_sources = HashSet::new();
    let mut unclear_names = HashSet::new();
    for (name, candidates) in by_name {
        let is_clash = candidates.len() > 1;
        for Wanted {
            source,
            output,
            result,
        } in candidates
        {
            let note = match result {
                Ok(result) if !is_clash => {
                    wanted.insert(output, result);
                    continue;
                }
                Ok(_) => Note::SameName(output),
                Err(note) => note,
            };
            notes.push((source.clone(), note));
            skipped_sources.insert(source);
            unclear_names.insert(name.clone());
        }
    }

    // What we made from files that are gone, and may be able to move.
    let is_unreadable = |path: &Path| {
        let folders = now.unreadable_folders;
        folders.iter().any(|folder| path.starts_with(folder))
    };
    let mut movable: HashMap<Fingerprint, BTreeMap<&Path, &Made>> = HashMap::new();
    for (output, made) in now.made {
        let source = &made.origin.source;
        if is_intact(now, output)
            && !wanted.contains_key(output)
            && !now.files.contains_key(source)
            && !is_unreadable(source)
        {
            let same = movable.entry(made.origin.identity).or_default();
            same.insert(output, made);
        }
    }

    let mut moves = Vec::new();
    let mut moved = HashSet::new();
    let mut makes = Vec::new();
    for (output, (origin, picture)) in &wanted {
        let made = now.made.get(output);
        if made.is_some_and(|made| made.origin == *origin) && is_intact(now, output) {
            continue;
        }
        // A copy may be the last one if its original isn't there anymore.
        let can_replace = made.is_some_and(|made| {
            made.origin.method != Method::Copy || now.files.contains_key(&made.origin.source)
        });
        let existing = if !now.copy.contains_key(output) {
            Existing::None
        } else if can_replace && is_intact(now, output) {
            Existing::Replace
        } else {
            Existing::Trash
        };
        let from = movable
            .get_mut(&origin.identity)
            .and_then(BTreeMap::pop_first);
        if let Some((from, _)) = from {
            moved.insert(from);
            moves.push(Action::Move {
                from: from.to_owned(),
                to: output.clone(),
                origin: origin.clone(),
                existing,
            });
        } else {
            makes.push(Action::Make {
                output: output.clone(),
                origin: origin.clone(),
                picture: picture.clone(),
                existing,
            });
        }
    }

    let mut removals = Vec::new();
    for file in now.copy.keys() {
        let made = now.made.get(file);
        let source = made.map(|made| made.origin.source.as_path());
        let has_unclear_source = is_unreadable(file)
            || source
                .is_some_and(|source| skipped_sources.contains(source) || is_unreadable(source))
            || unclear_names.contains(&comparable(file));
        if wanted.contains_key(file) || moved.contains(file.as_path()) || has_unclear_source {
            continue;
        }
        removals.push(match made {
            Some(made) if is_intact(now, file) => match made.origin.method {
                Method::Opus | Method::Avif => Action::Delete(file.clone()),
                Method::Copy => Action::Trash(file.clone(), Leftover::Copied),
            },
            _ => Action::Trash(file.clone(), Leftover::Unknown),
        });
    }
    removals.sort_by(|a, b| removed(a).cmp(&removed(b)));

    let mut forget: Vec<_> = now
        .made
        .keys()
        .filter(|output| !now.copy.contains_key(*output) && !wanted.contains_key(*output))
        .cloned()
        .collect();
    forget.sort();
    notes.sort_by(|(a, _), (b, _)| a.cmp(b));

    moves.append(&mut makes);
    moves.append(&mut removals);
    Ok(Plan {
        actions: moves,
        notes,
        forget,
        files_in_copy: now.copy.len(),
    })
}

fn removed(action: &Action) -> Option<&Path> {
    match action {
        Action::Delete(file) | Action::Trash(file, _) => Some(file),
        Action::Move { .. } | Action::Make { .. } => None,
    }
}

/// Whether a file in the copy is still exactly what we made.
///
/// This ignores the time that programs can't set, because it also changes when
/// only the permissions do.
fn is_intact(now: &Situation<'_>, output: &Path) -> bool {
    let (Some(made), Some(stamp)) = (now.made.get(output), now.copy.get(output)) else {
        return false;
    };
    (made.stamp.size, made.stamp.modified) == (stamp.size, stamp.modified)
}

/// Two paths that Android's shared storage can't tell apart give the same result.
fn comparable(path: &Path) -> Vec<u8> {
    match path.to_str() {
        Some(path) => path
            .nfd()
            .flat_map(char::to_lowercase)
            .nfd()
            .collect::<String>()
            .into_bytes(),
        None => path.as_os_str().as_encoded_bytes().to_owned(),
    }
}

/// What each file in the library should become, without looking at the copy.
fn want_everything(now: &Situation<'_>, notes: &mut Vec<(PathBuf, Note)>) -> Vec<Wanted> {
    let library = now.library;
    let tracks: HashMap<&Path, &LibraryTrack> = library
        .tracks()
        .iter()
        .map(|track| (track.track.path.as_path(), track))
        .collect();
    let unreadable: HashMap<&Path, &str> = library
        .unreadable()
        .iter()
        .map(|file| (file.path.as_path(), file.error.as_str()))
        .collect();

    let mut everything = Vec::new();
    for (path, &stamp) in now.files {
        let copied = || convert_whole(Method::Copy, path, stamp);
        let wanted = if let Some(track) = tracks.get(path.as_path()) {
            let audio = &track.track.audio;
            match audio.codec {
                Codec::Flac | Codec::Alac | Codec::Pcm => encode_song(now, track, stamp),
                Codec::WavPack | Codec::MonkeysAudio | Codec::Dsd => {
                    notes.push((path.clone(), Note::NotEncoded));
                    copied()
                }
                Codec::Mp3
                | Codec::Aac
                | Codec::Opus
                | Codec::Vorbis
                | Codec::Speex
                | Codec::Musepack => copied(),
            }
        } else if let Some(error) = unreadable.get(path.as_path()) {
            if may_be_lossless(path) {
                Wanted {
                    source: path.clone(),
                    output: Method::Opus.output(path),
                    result: Err(Note::Unreadable((*error).to_owned())),
                }
            } else {
                notes.push((path.clone(), Note::NotEncoded));
                copied()
            }
        } else if FileKind::of(path) == FileKind::Image {
            if !is_cover(path) {
                continue;
            }
            match path.extension().and_then(|extension| extension.to_str()) {
                Some(e) if e.eq_ignore_ascii_case("avif") => copied(),
                Some(e) if e.eq_ignore_ascii_case("jxl") => {
                    notes.push((path.clone(), Note::NotEncoded));
                    copied()
                }
                _ => convert_whole(Method::Avif, path, stamp),
            }
        } else {
            copied()
        };
        everything.push(wanted);
    }
    everything
}

/// Whether a song that we can't read could be one that we should encode. If it's
/// damaged, copying it would replace what we encoded while it was fine.
fn may_be_lossless(path: &Path) -> bool {
    let extension = path.extension().and_then(|extension| extension.to_str());
    extension.is_some_and(|extension| {
        ["flac", "m4a", "m4b", "wav", "aif", "aiff", "aifc"]
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    })
}

/// For files where the content doesn't matter to us.
fn convert_whole(method: Method, path: &Path, stamp: Stamp) -> Wanted {
    let mut fields = Fields::new(method);
    fields.stamp(stamp);
    let identity = fields.finish();
    // Someone can change a file and set its time back, but this notices.
    fields.number(stamp.changed.cast_unsigned());
    let origin = Origin {
        source: path.to_owned(),
        method,
        version: fields.finish(),
        identity,
    };
    Wanted {
        source: path.to_owned(),
        output: method.output(path),
        result: Ok((origin, Picture::None)),
    }
}

fn encode_song(now: &Situation<'_>, track: &LibraryTrack, stamp: Stamp) -> Wanted {
    let audio = &track.track.audio;
    let path = &track.track.path;
    let wanted = |result| Wanted {
        source: path.clone(),
        output: Method::Opus.output(path),
        result,
    };
    if let Some(note) = cannot_encode(audio) {
        return wanted(Err(note));
    }

    let covers = &now.library.albums()[track.album].covers;
    // With one cover for each disc, take the right one.
    let cover = covers
        .iter()
        .find(|cover| cover.parent() == path.parent())
        .or(covers.first());
    let picture = match (audio.has_picture, cover) {
        (true, Some(_)) => Picture::Small,
        (true, None) => Picture::Full,
        (false, Some(cover)) => Picture::SmallOf(cover.clone()),
        (false, None) => Picture::None,
    };

    // Everything that ends up in the Opus file. This leaves out the time that
    // programs can't set, because encoding again is slow and the tags and the
    // checksum already say enough.
    let mut fields = Fields::new(Method::Opus);
    fields.number(now.settings.bitrate.into());
    fields.stamp(stamp);
    fields.bytes(audio.md5.as_ref().map_or(&[], |md5| md5));
    let tags = track.track.tags.entries();
    fields.number(tags.len() as u64);
    for entry in tags {
        match entry {
            Entry::Field { name, value } => {
                fields.bytes(name.as_bytes());
                fields.bytes(value.as_bytes());
            }
            Entry::Malformed(bytes) => fields.bytes(bytes),
        }
    }
    match &picture {
        Picture::None => fields.number(0),
        Picture::Small => fields.number(1),
        Picture::Full => fields.number(2),
        Picture::SmallOf(cover) => {
            fields.number(3);
            if let Some(&stamp) = now.files.get(cover) {
                fields.stamp(stamp);
            }
        }
    }
    let fingerprint = fields.finish();
    wanted(Ok((
        Origin {
            source: path.clone(),
            method: Method::Opus,
            version: fingerprint,
            identity: fingerprint,
        },
        picture,
    )))
}

fn cannot_encode(audio: &Audio) -> Option<Note> {
    // What sincope converts to 48 kHz, which is what Opus needs.
    if !matches!(
        audio.sample_rate,
        44_100 | 48_000 | 88_200 | 96_000 | 176_400 | 192_000
    ) {
        return Some(Note::SampleRate(audio.sample_rate));
    }
    // More than that has no standard order.
    (!(1..=8).contains(&audio.channels)).then_some(Note::Channels(audio.channels))
}

/// Turns values into a [`Fingerprint`].
///
/// The derived `Hash` isn't used, because it may change with the compiler. Then
/// everything would be encoded again.
struct Fields(SipHasher13);

impl Fields {
    fn new(method: Method) -> Self {
        let mut fields = Self(SipHasher13::new());
        fields.0.write(&match method {
            Method::Opus => [0, SONGS],
            Method::Avif => [1, COVERS],
            Method::Copy => [2, 0],
        });
        fields
    }

    fn number(&mut self, number: u64) {
        self.0.write(&number.to_le_bytes());
    }

    /// Starts with the length, so that `ab` and `c` differ from `a` and `bc`.
    fn bytes(&mut self, bytes: &[u8]) {
        self.number(bytes.len() as u64);
        self.0.write(bytes);
    }

    /// Only the part that stays the same if a file moves.
    fn stamp(&mut self, stamp: Stamp) {
        self.number(stamp.size);
        self.number(stamp.modified.cast_unsigned());
    }

    fn finish(&self) -> Fingerprint {
        Fingerprint(self.0.finish128().as_bytes())
    }
}
