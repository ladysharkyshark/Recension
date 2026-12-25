//! Carries out an import, one album after the other.
//!
//! 1. Prepare all files of an album in the work folder, which is on a fast disk.
//! 2. Remember in the index that they're ready.
//! 3. Copy them into a hidden folder in the library, and compare them.
//! 4. Move the album that they replace to the trash, if there is one.
//! 5. Rename them. A file that's already there is never replaced, unless only its tags
//!    differ. Then its old version stays in the hidden folder until the album is done.
//! 6. Remember in the index that the album is there.
//! 7. Move the originals to the trash, if someone wants that.
//!
//! An interruption can come at any time, even as a power cut. Before the second step,
//! the library is unchanged, and the originals are too. After it, [`finish`] can do the
//! rest, because each step can tell whether it has happened already. If a step fails
//! without an interruption, the ones before it get undone.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::{self, Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};

use recension_codec::decode;
use recension_core::import::{Content as Source, NewFile};
use recension_core::tags::{Key, Tags};
use recension_core::text::printable;
use recension_core::track::Conversion;
use recension_index::{Arriving, Index, Record, Role, Stamp};
use recension_tags::flac;

use crate::pool::{self, MEMORY, Outcome};
use crate::target::{Content, Target, Trashed, WORK, add_folders, delete_empty_folders, sync};

/// Makes the new file for a song. Tests use a pretend one.
pub trait Prepare: Sync {
    /// Checks the sound of `song`, converts it if necessary, and gives it these tags. A
    /// FLAC file without a checksum gets one.
    ///
    /// # Errors
    ///
    /// If the song is damaged, or if something would get lost.
    fn song(
        &self,
        song: Vec<u8>,
        conversion: Option<Conversion>,
        tags: &Tags,
    ) -> Result<Vec<u8>, String>;
}

/// Uses the real codecs.
#[derive(Clone, Copy, Debug)]
pub struct Codecs;

impl Prepare for Codecs {
    fn song(
        &self,
        mut song: Vec<u8>,
        conversion: Option<Conversion>,
        tags: &Tags,
    ) -> Result<Vec<u8>, String> {
        let song = if let Some(conversion) = conversion {
            recension_codec::to_flac(song, conversion).map_err(|error| error.to_string())?
        } else {
            let contents = recension_tags::read(Cursor::new(&song));
            let codec = contents.map_err(|error| error.to_string())?.audio.codec;
            if codec.is_lossless() {
                let missing = decode::check(song.clone()).map_err(|error| error.to_string())?;
                if let Some(md5) = missing {
                    flac::set_md5(&mut song, md5).map_err(|error| error.to_string())?;
                }
            }
            song
        };
        recension_tags::retag(&song, tags).map_err(|error| error.to_string())
    }
}

/// An album to import.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Album {
    /// What to call it.
    pub title: String,
    /// Its songs, in order.
    pub songs: Vec<Song>,
    /// The content of its cover, if it gets one.
    pub cover: Option<Arc<Vec<u8>>>,
    /// The new files, relative to the library.
    pub files: Vec<NewFile>,
    /// More new files, and what's in them.
    pub written: Vec<(PathBuf, Arc<Vec<u8>>)>,
    /// The files that they replace, also relative to the library. These go to the trash.
    pub replaced: Vec<(PathBuf, Stamp)>,
    /// Songs in the library that get a new version with the same name and sound. The old
    /// one doesn't go to the trash, because nothing gets lost.
    pub retagged: Vec<(PathBuf, Stamp)>,
    /// What goes to the trash in the end.
    pub originals: Vec<(PathBuf, Stamp)>,
}

/// A song to import.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Song {
    /// Where it is.
    pub source: PathBuf,
    /// Its state when the plan was made.
    pub stamp: Stamp,
    /// The tags it gets.
    pub tags: Tags,
}

/// Something happened during an import.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// About to prepare an album.
    Preparing {
        /// Its position in the plan.
        album: usize,
    },
    /// A song is ready.
    Prepared {
        /// How many songs are ready, from all albums.
        done: usize,
        /// How many there are.
        total: usize,
        /// Where it came from.
        file: PathBuf,
    },
    /// About to move an album into the library.
    MovingIn {
        /// Its position in the plan.
        album: usize,
    },
}

impl Event {
    /// Changes the position of the album.
    pub(crate) fn with_album(self, change: impl Fn(usize) -> usize) -> Self {
        match self {
            Self::Preparing { album } => Self::Preparing {
                album: change(album),
            },
            Self::MovingIn { album } => Self::MovingIn {
                album: change(album),
            },
            Self::Prepared { .. } => self,
        }
    }
}

/// What an import did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// The albums that are in the library now, by their position in the plan.
    pub imported: Vec<usize>,
    /// The albums that aren't, and why. Their originals are unchanged, and so is the
    /// library.
    pub failures: Vec<(usize, String)>,
    /// Originals that should be in the trash, but aren't, and why.
    pub kept_originals: Vec<(PathBuf, String)>,
    /// Whether it was stopped early.
    pub cancelled: bool,
}

/// Why an import had to stop. Whatever was finished before stays.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The library isn't there anymore.
    #[error("the library is gone: {0}")]
    NoLibrary(io::Error),
    /// The folder for prepared files can't be used.
    #[error("couldn't clean up after an earlier import: {0}")]
    CleanUp(io::Error),
    /// An album is only partly in the library.
    #[error(
        "couldn't finish moving an album into the library: {0}\n\
         Recension will try again before it changes the library the next time. Your old \
         files are still there, or in the trash."
    )]
    Unfinished(String),
    /// The index can't be used.
    #[error(transparent)]
    Index(#[from] recension_index::Error),
}

/// Everything an import needs.
#[derive(Debug)]
pub struct Run<'a, T, P> {
    /// Where the originals are. Their paths are absolute.
    pub sources: &'a T,
    /// The folder for prepared files.
    pub work: &'a T,
    /// The library.
    pub library: &'a T,
    /// Makes the new files.
    pub prepare: &'a P,
    /// How many songs to prepare at once.
    pub threads: usize,
}

impl<T: Target, P: Prepare> Run<'_, T, P> {
    /// Imports these albums. This may only happen after [`finish`], while no one else
    /// imports anything. Before each album, `check` tells whether the library is still
    /// there.
    ///
    /// Stops soon after `cancel` becomes true. An album that's already on its way into
    /// the library still gets there.
    ///
    /// # Errors
    ///
    /// If it's pointless to continue. If only one album has a problem, that's in the
    /// summary instead.
    pub fn run(
        &self,
        albums: &[Album],
        index: &mut Index,
        check: impl Fn() -> io::Result<()>,
        mut report: impl FnMut(Event),
        cancel: &AtomicBool,
    ) -> Result<Summary, Error> {
        let mut summary = Summary::default();
        let total = albums.iter().map(|album| album.songs.len()).sum();
        let mut done = 0;
        for (position, album) in albums.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            check().map_err(Error::NoLibrary)?;
            report(Event::Preparing { album: position });
            let number = u32::try_from(position).expect("there aren't that many albums");
            let before = done;
            let prepared = self.prepare(number, album, cancel, |file| {
                done += 1;
                report(Event::Prepared { done, total, file });
            });
            done = before + album.songs.len();
            let files = match prepared {
                Ok(Some(files)) => files,
                Ok(None) => break,
                Err(error) => {
                    summary.failures.push((position, error));
                    self.work.clean_up().map_err(Error::CleanUp)?;
                    continue;
                }
            };

            check().map_err(Error::NoLibrary)?;
            report(Event::MovingIn { album: position });
            index.announce_album(number, &files)?;
            match move_in(number, &files, index, self.work, self.library) {
                Ok(()) => {}
                Err(failure) if failure.is_undone => {
                    index.forget_album(number)?;
                    summary.failures.push((position, failure.error));
                    self.library.clean_up().map_err(Error::CleanUp)?;
                    self.work.clean_up().map_err(Error::CleanUp)?;
                    continue;
                }
                Err(failure) => return Err(Error::Unfinished(failure.error)),
            }
            summary.imported.push(position);
            let kept = trash_originals(number, &files, index, self.sources)?;
            summary.kept_originals.extend(kept);
            // The album is there, so this can also happen before the next import.
            let _ = self.work.clean_up();
            let _ = self.library.clean_up();
        }
        let _ = self.work.clean_up();
        summary.cancelled = cancel.load(Ordering::Relaxed);
        Ok(summary)
    }

    /// Puts all files of an album into the work folder. Returns `None` if cancelled.
    fn prepare(
        &self,
        number: u32,
        album: &Album,
        cancel: &AtomicBool,
        report: impl FnMut(PathBuf),
    ) -> Result<Option<Vec<Arriving>>, String> {
        let stamps = pool::run(
            self.threads,
            cancel,
            |job: Job<'_>| self.prepare.song(job.content, job.conversion, job.tags),
            |jobs, outcomes| self.feed(number, album, jobs, outcomes, report),
        )?;
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let arriving = |role, (path, stamp): &(PathBuf, Stamp)| Arriving {
            role,
            path: path.clone(),
            stamp: *stamp,
        };
        let files = album.files.iter().map(|file| &file.path);
        let files = files.chain(album.written.iter().map(|(path, _)| path));
        let new = files.zip(stamps).map(|(path, stamp)| Arriving {
            role: Role::New,
            path: path.clone(),
            stamp,
        });
        let old = album.replaced.iter().map(|old| arriving(Role::Old, old));
        let retagged = album.retagged.iter();
        let old = old.chain(retagged.map(|old| arriving(Role::Retagged, old)));
        let originals = album.originals.iter();
        let originals = originals.map(|original| arriving(Role::Original, original));
        Ok(Some(new.chain(old).chain(originals).collect()))
    }

    /// Reads songs for the other threads, and writes what they made. Returns the state
    /// of each new file, which is useless if cancelled.
    fn feed<'a>(
        &self,
        number: u32,
        album: &'a Album,
        jobs: &Sender<(usize, Job<'a>)>,
        outcomes: &Receiver<(usize, Outcome<Vec<u8>>)>,
        mut report: impl FnMut(PathBuf),
    ) -> Result<Vec<Stamp>, String> {
        let write = |position: usize, content: &[u8]| {
            let file = prepared(number, position);
            let stamp = self.work.create(&file, &mut Content::Bytes(content));
            stamp.map_err(|error| format!("couldn't write to the work folder: {error}"))
        };
        let mut stamps = vec![Stamp::UNKNOWN; album.files.len()];
        for (index, (_, content)) in album.written.iter().enumerate() {
            stamps.push(write(album.files.len() + index, content)?);
        }
        let mut songs = Vec::new();
        for (position, file) in album.files.iter().enumerate() {
            match file.content {
                Source::Song(song, conversion) => {
                    songs.push((position, &album.songs[song], conversion));
                }
                Source::Lyrics(song) => {
                    let lyrics = album.songs[song].tags.first(Key::Lyrics);
                    stamps[position] = write(position, lyrics.unwrap_or_default().as_bytes())?;
                }
                Source::Cover => {
                    let cover = album.cover.as_ref().expect("the plan has one");
                    stamps[position] = write(position, cover)?;
                }
            }
        }

        let mut songs = songs.into_iter();
        let mut working: HashMap<usize, (&Song, usize)> = HashMap::new();
        let mut memory = 0;
        loop {
            while working.len() < 2 * self.threads.max(1)
                && memory < MEMORY
                && let Some((position, song, conversion)) = songs.next()
            {
                let content = self
                    .read(song)
                    .map_err(|error| about(&song.source, error))?;
                let size = content.len();
                memory += size;
                working.insert(position, (song, size));
                let job = Job {
                    content,
                    conversion,
                    tags: &song.tags,
                };
                jobs.send((position, job))
                    .expect("the receiver lives longer than this");
            }
            if working.is_empty() {
                return Ok(stamps);
            }
            let (position, outcome) = outcomes
                .recv()
                .expect("the threads work until there are no more jobs");
            let (song, size) = working.remove(&position).expect("each job has one outcome");
            memory -= size;
            match outcome {
                Outcome::Done(content) => stamps[position] = write(position, &content)?,
                Outcome::Failed(error) => return Err(about(&song.source, error)),
                Outcome::Cancelled => return Ok(stamps),
            }
            report(song.source.clone());
        }
    }

    /// Reads a song, unless it isn't what it was for the plan. It may still be
    /// downloading.
    fn read(&self, song: &Song) -> io::Result<Vec<u8>> {
        let check = || match self.sources.stamp(&song.source)? {
            Some(stamp) if stamp == song.stamp => Ok(()),
            Some(_) => Err(io::Error::other("it has just been changed")),
            None => Err(io::ErrorKind::NotFound.into()),
        };
        check()?;
        let mut content = Vec::new();
        self.sources.open(&song.source)?.read_to_end(&mut content)?;
        check()?;
        Ok(content)
    }
}

/// Work for the other threads.
struct Job<'a> {
    content: Vec<u8>,
    conversion: Option<Conversion>,
    tags: &'a Tags,
}

/// Where a new file is until it gets its name, both in the work folder and in the
/// library.
fn prepared(album: u32, position: usize) -> PathBuf {
    Path::new(WORK)
        .join(album.to_string())
        .join(position.to_string())
}

fn about(file: &Path, error: impl std::fmt::Display) -> String {
    format!("{}: {error}", printable(&file.to_string_lossy()))
}

/// Why an album isn't in the library.
struct Failure {
    error: String,
    /// Whether the library is as it was before.
    is_undone: bool,
}

/// Moves an album into the library, or whatever is missing of it.
fn move_in(
    number: u32,
    files: &[Arriving],
    index: &mut Index,
    work: &impl Target,
    library: &impl Target,
) -> Result<(), Failure> {
    let untouched = |error| Failure {
        error,
        is_undone: true,
    };
    let mut steps = look(number, files, work, library).map_err(untouched)?;
    copy(number, files, &steps, work, library).map_err(untouched)?;

    let mut undo = Vec::new();
    let result = rename(number, files, &steps, library, &mut undo).and_then(|()| {
        for (position, record) in &mut steps.records {
            let path = &files[*position].path;
            let stamp = library.stamp(path).map_err(|error| about(path, error))?;
            record.stamp = stamp.ok_or_else(|| about(path, "it's gone again"))?;
        }
        let records: Vec<_> = steps
            .records
            .into_iter()
            .map(|(_, record)| record)
            .collect();
        index
            .settle_album(number, &records, &paths(files, Role::Old))
            .map_err(|error| error.to_string())
    });
    let Err(error) = result else {
        let old = files.iter().filter(|file| file.role == Role::Old);
        delete_empty_folders(library, old.map(|file| &file.path));
        return Ok(());
    };

    let mut is_undone = true;
    for step in undo.iter().rev() {
        let result = match step {
            Undo::Restore(trashed) => library.restore(trashed),
            Undo::Rename(position) => {
                let (from, to) = (&files[*position].path, prepared(number, *position));
                library.rename(from, &to, false)
            }
            Undo::Retag(position) => {
                library.rename(&prepared(number, *position), &files[*position].path, true)
            }
        };
        is_undone &= result.is_ok();
    }
    is_undone &= sync(library, &folders(files)).is_ok();
    let new = files.iter().filter(|file| file.role == Role::New);
    delete_empty_folders(library, new.map(|file| &file.path));
    Err(Failure { error, is_undone })
}

fn paths(files: &[Arriving], role: Role) -> Vec<&Path> {
    let files = files.iter().filter(|file| file.role == role);
    files.map(|file| file.path.as_path()).collect()
}

/// The folders in the library where names change.
fn folders(files: &[Arriving]) -> BTreeSet<PathBuf> {
    let mut folders = BTreeSet::new();
    for file in files.iter().filter(|file| file.role != Role::Original) {
        add_folders(&mut folders, &file.path);
    }
    folders
}

/// What's left to do for an album. The numbers are positions in the list of its files.
struct Steps {
    /// New files that aren't in the library yet.
    missing: Vec<usize>,
    /// Old files that are still there.
    old: Vec<usize>,
    /// Songs that still have their old tags.
    retagged: HashMap<PathBuf, usize>,
    /// What the index should know about all new files, except for the stamp.
    records: Vec<(usize, Record)>,
}

/// Finds out what an earlier attempt has done, and makes sure that nothing unexpected
/// is in the way.
fn look(
    number: u32,
    files: &[Arriving],
    work: &impl Target,
    library: &impl Target,
) -> Result<Steps, String> {
    let old: HashMap<_, _> = files
        .iter()
        .filter(|file| matches!(file.role, Role::Old | Role::Retagged))
        .map(|file| (&file.path, file.stamp))
        .collect();
    let mut steps = Steps {
        missing: Vec::new(),
        old: Vec::new(),
        retagged: HashMap::new(),
        records: Vec::new(),
    };
    let mut present = HashSet::new();
    for (position, file) in files.iter().enumerate() {
        let path = &file.path;
        if file.role != Role::New {
            continue;
        }
        let from = prepared(number, position);
        let look = || -> io::Result<_> {
            let state = library.stamp(path)?;
            let is_old = |state| old.get(path).is_some_and(|&old| is_same(old, state));
            let is_present = match state {
                Some(state) if !is_old(state) => {
                    if !library.is_same(path, &mut work.open(&from)?)? {
                        return Err(io::Error::other(if old.contains_key(path) {
                            "it has just been changed"
                        } else {
                            "there's another file with this name now"
                        }));
                    }
                    true
                }
                _ => false,
            };
            let content = crate::scan::content(path, || work.open(&from))?;
            Ok((is_present, content))
        };
        let (is_present, content) = look().map_err(|error| about(path, error))?;
        if is_present {
            present.insert(path);
        } else {
            steps.missing.push(position);
        }
        let record = Record {
            path: path.clone(),
            stamp: Stamp::UNKNOWN,
            content,
        };
        steps.records.push((position, record));
    }
    for (position, file) in files.iter().enumerate() {
        let path = &file.path;
        if !matches!(file.role, Role::Old | Role::Retagged) || present.contains(path) {
            continue;
        }
        match library.stamp(path).map_err(|error| about(path, error))? {
            Some(state) if is_same(state, file.stamp) => {
                if file.role == Role::Old {
                    steps.old.push(position);
                } else {
                    steps.retagged.insert(path.clone(), position);
                }
            }
            Some(_) => return Err(about(path, "it has just been changed")),
            // It's in the trash already.
            None => {}
        }
    }
    Ok(steps)
}

/// Renaming a file changes the third time.
fn is_same(a: Stamp, b: Stamp) -> bool {
    (a.size, a.modified) == (b.size, b.modified)
}

/// Copies the missing files into the library's hidden folder, and compares them.
fn copy(
    number: u32,
    files: &[Arriving],
    steps: &Steps,
    work: &impl Target,
    library: &impl Target,
) -> Result<(), String> {
    let copy = |&position: &usize| {
        let file = prepared(number, position);
        if library.stamp(&file)?.is_some() {
            // An earlier attempt may have stopped in the middle of it.
            library.delete(&file)?;
        }
        library
            .create(&file, &mut Content::File(&mut work.open(&file)?))
            .map(drop)
    };
    let compare = |&position: &usize| {
        let file = prepared(number, position);
        if library.is_same(&file, &mut work.open(&file)?)? {
            return Ok(());
        }
        Err(io::Error::other(
            "the disk returned something else than we wrote",
        ))
    };
    // Only compare once everything is written. Then less of it is still in memory.
    let about = |position: &usize, error| about(&files[*position].path, error);
    for position in &steps.missing {
        copy(position).map_err(|error| about(position, error))?;
    }
    for position in &steps.missing {
        compare(position).map_err(|error| about(position, error))?;
    }
    Ok(())
}

/// How to go back.
enum Undo {
    Restore(Trashed),
    /// This file has its final name.
    Rename(usize),
    /// This song has its new tags. Its old version is in the hidden folder.
    Retag(usize),
}

/// Exchanges the old files for the new ones.
fn rename(
    number: u32,
    files: &[Arriving],
    steps: &Steps,
    library: &impl Target,
    undo: &mut Vec<Undo>,
) -> Result<(), String> {
    for &position in &steps.old {
        let path = &files[position].path;
        let trashed = library
            .trash(path)
            .map_err(|error| format!("couldn't move {} to the trash: {error}", path.display()))?;
        undo.push(Undo::Restore(trashed));
    }
    for &position in &steps.missing {
        let path = &files[position].path;
        if let Some(&old) = steps.retagged.get(path) {
            retag(number, position, &files[old], old, library)
                .map_err(|error| about(path, error))?;
            undo.push(Undo::Retag(old));
            continue;
        }
        library
            .rename(&prepared(number, position), path, false)
            .map_err(|error| about(path, error))?;
        undo.push(Undo::Rename(position));
    }
    sync(library, &folders(files)).map_err(|error| error.to_string())
}

/// Puts the song at position `new` in the place of `old`, which goes into the hidden
/// folder. There's a complete song with this name at any time.
fn retag(
    number: u32,
    new: usize,
    old: &Arriving,
    old_position: usize,
    library: &impl Target,
) -> io::Result<()> {
    let (new, kept) = (prepared(number, new), prepared(number, old_position));
    if library.stamp(&kept)?.is_some() {
        // An earlier attempt has stopped right after this. It's the same file.
        library.delete(&kept)?;
    }
    library.link(&old.path, &kept)?;
    // Copying the album can take a while. In the meantime, another program could have
    // changed this song, and that wouldn't be in the trash.
    if !library
        .stamp(&kept)?
        .is_some_and(|now| is_same(now, old.stamp))
    {
        return Err(io::Error::other("it has just been changed"));
    }
    // Some file systems have no permissions.
    let _ = library.copy_permissions(&old.path, &new);
    library.rename(&new, &old.path, true)
}

/// Moves the originals of an album to the trash, and forgets about it. Returns those
/// that are still there, and why.
fn trash_originals(
    number: u32,
    files: &[Arriving],
    index: &Index,
    sources: &impl Target,
) -> Result<Vec<(PathBuf, String)>, Error> {
    let mut kept = Vec::new();
    for file in files.iter().filter(|file| file.role == Role::Original) {
        let result = match sources.stamp(&file.path) {
            // An earlier attempt has moved it already.
            Ok(None) => Ok(()),
            Ok(Some(stamp)) if stamp == file.stamp => sources.trash(&file.path).map(drop),
            Ok(Some(_)) => Err(io::Error::other("it has just been changed")),
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            kept.push((file.path.clone(), error.to_string()));
        }
    }
    index.forget_album(number)?;
    Ok(kept)
}

/// Finishes the albums that were on their way into the library during an interruption,
/// and deletes what was left of others. Returns originals that couldn't be moved to the
/// trash, and why.
///
/// # Errors
///
/// If that's not possible. Then nothing gets lost, and it can be tried again.
pub fn finish(
    index: &mut Index,
    sources: &impl Target,
    work: &impl Target,
    library: &impl Target,
) -> Result<Vec<(PathBuf, String)>, Error> {
    let mut kept = Vec::new();
    for (number, files) in index.arriving()? {
        if files.iter().any(|file| file.role == Role::New) {
            move_in(number, &files, index, work, library)
                .map_err(|failure| Error::Unfinished(failure.error))?;
        }
        kept.extend(trash_originals(number, &files, index, sources)?);
    }
    library.clean_up().map_err(Error::CleanUp)?;
    work.clean_up().map_err(Error::CleanUp)?;
    Ok(kept)
}

/// Gives up on albums that [`finish`] can't finish. Their files that are already in the
/// library go to the trash. If they replaced an album, that one is in the trash as well.
/// Songs that only got new tags stay, with the old tags if they're still there.
///
/// # Errors
///
/// If that's not possible.
pub fn give_up(index: &mut Index, work: &impl Target, library: &impl Target) -> Result<(), Error> {
    for (number, files) in index.arriving()? {
        let old: HashMap<_, _> = files
            .iter()
            .filter(|file| matches!(file.role, Role::Old | Role::Retagged))
            .map(|file| (&file.path, file.stamp))
            .collect();
        for (position, file) in files.iter().enumerate() {
            if file.role != Role::New {
                continue;
            }
            let trash = || -> io::Result<()> {
                let Some(state) = library.stamp(&file.path)? else {
                    return Ok(());
                };
                let retagged = |it: &Arriving| it.role == Role::Retagged && it.path == file.path;
                let retagged = files.iter().position(retagged);
                let is_old = old
                    .get(&file.path)
                    .is_some_and(|&stamp| is_same(stamp, state));
                let from = prepared(number, position);
                // Without the prepared file, we can't tell whether it's ours.
                if !is_old
                    && work.stamp(&from)?.is_some()
                    && library.is_same(&file.path, &mut work.open(&from)?)?
                {
                    let Some(retagged) = retagged else {
                        return library.trash(&file.path).map(drop);
                    };
                    let kept = prepared(number, retagged);
                    if library.stamp(&kept)?.is_some() {
                        library.rename(&kept, &file.path, true)?;
                    }
                }
                Ok(())
            };
            trash().map_err(|error| Error::Unfinished(about(&file.path, error)))?;
        }
        index.forget_album(number)?;
    }
    library.clean_up().map_err(Error::CleanUp)?;
    work.clean_up().map_err(Error::CleanUp)
}
