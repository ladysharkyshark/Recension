//! Changes the tags, lyrics and covers of albums that are in the library already.
//!
//! 1. [`Engine::open_edit`] reads the albums again, and looks for what they lack.
//! 2. Someone looks at each [`Album`], and changes whatever they want.
//! 3. [`Edit::plan`] shows every tag and every file that would change.
//! 4. [`Edit::run`] does it. [`Engine::undo`] can take it back.
//!
//! The sound always stays the same. Old covers and lyrics files go to the trash.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use recension_codec::picture;
use recension_core::import::{Content, NewFile};
use recension_core::library::{Library, LibraryTrack};
use recension_core::lyrics;
use recension_core::problem::{Problem, ProblemKind};
use recension_core::tags::{Entry, Tags};
use recension_core::track::{Audio, Codec};
use recension_index::Stamp;
use recension_match::Preferences;
use recension_musicbrainz::api::transport::BlockingTransport;
use recension_musicbrainz::{Client, Error as MusicBrainzError};
use recension_web::{Client as Web, Transport};

use crate::files::{Disk, Files, stamp};
use crate::import::{Cover, CoverOrigin, Event, Folders, Online, about, run, web};
use crate::matching::{find, find_text, picks};
use crate::scan::{self, Options};
use crate::{Engine, Running, real_path};

mod album;

/// No cover is larger than this.
const MOST_BYTES: u64 = 50 << 20;

pub use album::{Album, Change, InvalidName, Planned};

/// Why nothing can be edited. Nothing has changed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// One of the folders can't be read.
    #[error("couldn't read the folder {}: {error}", folder.display())]
    Unreadable {
        /// The folder.
        folder: PathBuf,
        /// What the system said.
        error: String,
    },
    /// The files have other names now, or they're gone.
    #[error("the album isn't there anymore")]
    Gone,
}

/// Albums, and what someone wants to change about them. Until this is dropped, no one
/// else can change the library.
#[derive(Debug)]
pub struct Edit {
    /// The albums.
    pub albums: Vec<Album>,
    engine: Engine,
    /// Open and locked.
    lock: Arc<File>,
}

/// What a change did.
#[derive(Clone, Debug, Default)]
pub struct Done {
    /// The albums that changed, by their position, and those that didn't.
    pub summary: run::Summary,
    /// How to take it back.
    pub undo: Undo,
    /// The new state of files whose old content came back, by their state back then.
    renewed: HashMap<(PathBuf, Stamp), Stamp>,
}

/// Takes back a change.
#[derive(Clone, Debug, Default)]
pub struct Undo {
    changes: Vec<Exchange>,
}

impl Undo {
    /// Whether nothing has changed.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    /// The titles of the albums.
    pub fn titles(&self) -> impl Iterator<Item = &str> {
        self.changes.iter().map(|change| &*change.album.title)
    }
}

/// A change to an album that can be turned around.
#[derive(Clone, Debug)]
struct Exchange {
    album: run::Album,
    /// The tags of its songs before that.
    before: Vec<Tags>,
    /// One of its songs. If it isn't there, the library may not be mounted.
    witness: (PathBuf, Stamp),
    /// If this takes back another change, that's what the files were before it.
    was: Vec<(PathBuf, Stamp)>,
}

impl Engine {
    /// Reads these albums again, which are positions in [`Library::albums`]. Then it
    /// looks for what they lack: lyrics, covers, the release, or tags. Without any
    /// `fixes`, this doesn't go online.
    ///
    /// First, this finishes an interrupted import, if there is one. The result is `None`
    /// if cancelled.
    ///
    /// # Panics
    ///
    /// If `albums` has other positions.
    #[must_use = "dropping this cancels it"]
    pub fn open_edit(
        &self,
        library: &Library,
        albums: &[usize],
        fixes: BTreeSet<ProblemKind>,
    ) -> Running<Event, Option<Edit>> {
        let engine = self.clone();
        // Positions can change with the scan.
        let mut songs = HashSet::new();
        let mut folders = BTreeSet::new();
        for &album in albums {
            let album = &library.albums()[album];
            let tracks = &library.tracks()[album.tracks.clone()];
            songs.extend(tracks.iter().map(|track| track.track.path.clone()));
            folders.insert(album.folder.clone());
        }
        Running::start(move |report, cancel| {
            let Some(mut edit) = engine.read_albums(&songs, folders, &fixes, report, cancel)?
            else {
                return Ok(None);
            };
            if !fixes.is_empty() {
                let client = engine.client(cancel, false)?;
                let web = web(cancel);
                let preferences = engine.preferences();
                if !look_up_all(&client, &web, &mut edit.albums, &preferences, report) {
                    return Ok(None);
                }
            }
            Ok(Some(edit))
        })
    }

    fn read_albums(
        &self,
        songs: &HashSet<PathBuf>,
        folders: BTreeSet<PathBuf>,
        fixes: &BTreeSet<ProblemKind>,
        report: &dyn Fn(Event),
        cancel: &AtomicBool,
    ) -> Result<Option<Edit>, crate::Error> {
        let lock = self.lock_import()?;
        let mut index = self.open_index()?;
        let report = |event| report(Event::Library(event));
        let root = real_path(&self.config.library);
        let disk = Disk::new(root.clone());
        if index.arriving()?.is_empty() {
            let mut separate: Vec<PathBuf> = Vec::new();
            // Folders come after the ones around them.
            for folder in folders {
                if !separate.iter().any(|other| folder.starts_with(other)) {
                    separate.push(folder);
                }
            }
            let options = Options::default();
            let scan = scan::scan_folders(&disk, separate, &mut index, options, report, cancel)?;
            if let Some((folder, error)) = scan.unreadable_folders.into_iter().next() {
                return Err(Error::Unreadable { folder, error }.into());
            }
        }
        self.finish_interrupted(cancel)?;
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }

        let library = self.library()?;
        let stamps = index.stamps()?;
        let picks = picks(&index, &library)?;
        let new = Folders {
            root: &root,
            disk: &disk,
            stamps: &stamps,
            others: &[],
            wants_covers: fixes.contains(&ProblemKind::Cover),
        };
        let mut albums = Vec::new();
        for (position, known) in library.albums().iter().enumerate() {
            let tracks = &library.tracks()[known.tracks.clone()];
            if !tracks.iter().any(|track| songs.contains(&track.track.path)) {
                continue;
            }
            let mut album = Album {
                found: new.read(&library, known),
                fixes: fixes.clone(),
                wants_release: false,
                lyrics: BTreeMap::new(),
                cover: None,
                typed: BTreeMap::new(),
                songs: tracks.iter().map(|track| song(&new, track)).collect(),
                covers: known
                    .covers
                    .iter()
                    .filter(|cover| cover.parent() == Some(&known.folder))
                    .map(|cover| (cover.clone(), new.stamp(cover)))
                    .collect(),
                folder: known.folder.clone(),
                lacks_cover: known.covers.is_empty(),
            };
            for (song, found) in album.songs.iter_mut().zip(&mut album.found.songs) {
                if found.audio.has_stray_id3 {
                    match new.content(&song.path).map_err(recension_tags::Error::from) {
                        Ok(content) => match recension_tags::stray_tags(&content) {
                            Ok(stray) => add(&mut found.tags, &stray),
                            Err(error) => song.obstacle = Some(error.to_string()),
                        },
                        Err(error) => song.obstacle = Some(error.to_string()),
                    }
                }
            }
            let lacks_tags = tracks.iter().any(|track| {
                let mut problems = track.problems.iter();
                problems.any(|problem| matches!(problem, Problem::MissingTag(_)))
            });
            album.wants_release = fixes.contains(&ProblemKind::MusicBrainz)
                || fixes.contains(&ProblemKind::Tags) && lacks_tags;
            // What someone chose counts more than the files.
            if let Some(pick) = picks.get(&position)
                && pick.is_chosen
                && let Some(release) = &pick.release
            {
                album.found.files.release = Some(release.id.clone());
                album.found.is_confirmed = true;
            }
            albums.push(album);
        }
        if albums.is_empty() {
            return Err(Error::Gone.into());
        }
        Ok(Some(Edit {
            albums,
            engine: self.clone(),
            lock,
        }))
    }

    /// Takes back a change, unless something else has changed the same files since then.
    /// Afterwards, call [`History::undone`]. The positions in its events and results
    /// count the albums that had changed.
    #[must_use = "dropping this cancels it"]
    pub fn undo(&self, undo: &Undo) -> Running<run::Event, Done> {
        let engine = self.clone();
        let changes = undo.changes.iter().cloned().enumerate().collect();
        Running::start(move |report, cancel| {
            let _lock = engine.lock_import()?;
            engine.finish_interrupted(cancel)?;
            engine.exchange(changes, report, cancel)
        })
    }

    /// Finishes an interrupted import, and cleans up after others.
    fn finish_interrupted(&self, cancel: &AtomicBool) -> Result<(), crate::Error> {
        let mut index = self.open_index()?;
        if index.arriving()?.is_empty() {
            let [sources, work, library] = self.import_folders();
            run::finish(&mut index, &sources, &work, &library)?;
        } else {
            self.scan_and_finish(&mut index, |_| (), cancel)?;
        }
        Ok(())
    }

    /// Changes these albums, and finds out how to take it back. Each one has a position
    /// for the events and results.
    fn exchange(
        &self,
        changes: Vec<(usize, Exchange)>,
        report: impl Fn(run::Event),
        cancel: &AtomicBool,
    ) -> Result<Done, crate::Error> {
        let library = Disk::new(self.config.library.clone());
        let read = |(path, state): &(PathBuf, Stamp)| {
            let read = || {
                let mut file = library.open(path)?;
                if stamp(&file.metadata()?) != *state {
                    return Err(io::Error::other("it has just been changed"));
                }
                let mut content = Vec::new();
                file.read_to_end(&mut content)?;
                Ok(content)
            };
            read().map_err(|error| about(path, error))
        };
        let mut failures = Vec::new();
        let mut positions = Vec::new();
        let mut albums = Vec::new();
        let mut backwards = Vec::new();
        for (position, change) in changes {
            // While the library isn't mounted, its folder can still be there.
            let check = library.open(&change.witness.0);
            let check = check.and_then(|file| file.metadata());
            let check = match check {
                Ok(now) if stamp(&now) == change.witness.1 => Ok(()),
                Ok(_) => Err(about(&change.witness.0, "it has just been changed")),
                Err(error) => Err(about(&change.witness.0, error)),
            };
            let old = check.and_then(|()| {
                let old = change.album.replaced.iter();
                old.map(read).collect::<Result<Vec<_>, _>>()
            });
            match old {
                Ok(old) => {
                    positions.push(position);
                    albums.push(change.album.clone());
                    backwards.push((change, old));
                }
                Err(error) => failures.push((position, error)),
            }
        }

        let report = |event: run::Event| report(event.with_album(|album| positions[album]));
        let mut summary = self.change_library(&albums, &run::Codecs, report, cancel)?;
        let stamps = self.open_index()?.stamps()?;
        let now = |path: &Path| stamps.get(path).copied().unwrap_or(Stamp::UNKNOWN);
        let mut done = Done::default();
        for (position, (change, old)) in backwards.into_iter().enumerate() {
            if !summary.imported.contains(&position) {
                continue;
            }
            let Exchange { album, before, .. } = change;
            for (path, state) in change.was {
                let new = now(&path);
                done.renewed.insert((path, state), new);
            }
            let retagged = album.retagged.iter();
            let replaced = album.replaced.iter();
            let was = retagged.chain(replaced.clone()).cloned().collect();
            let after = album.songs.iter().map(|song| song.tags.clone()).collect();
            let songs = album.songs.into_iter().zip(&album.retagged).zip(before);
            let songs = songs.map(|((song, (path, _)), tags)| run::Song {
                stamp: now(path),
                tags,
                ..song
            });
            let written = replaced.zip(old);
            let backwards = run::Album {
                title: album.title,
                songs: songs.collect(),
                files: album.files,
                written: written
                    .map(|((path, _), content)| (path.clone(), Arc::new(content)))
                    .collect(),
                replaced: album
                    .written
                    .into_iter()
                    .map(|(path, _)| (path.clone(), now(&path)))
                    .collect(),
                retagged: album
                    .retagged
                    .iter()
                    .map(|(path, _)| (path.clone(), now(path)))
                    .collect(),
                ..run::Album::default()
            };
            done.undo.changes.push(Exchange {
                album: backwards,
                before: after,
                witness: (change.witness.0.clone(), now(&change.witness.0)),
                was,
            });
        }
        for album in &mut summary.imported {
            *album = positions[*album];
        }
        for (album, _) in &mut summary.failures {
            *album = positions[*album];
        }
        summary.failures.extend(failures);
        summary.failures.sort();
        done.summary = summary;
        Ok(done)
    }
}

impl Edit {
    /// What would happen to each of the [`albums`](Self::albums).
    #[must_use]
    pub fn plan(&self) -> Vec<Planned> {
        self.albums.iter().map(Album::plan).collect()
    }

    /// Changes the albums. The plan has to be for this edit, with the same decisions.
    /// Albums whose plan is [empty](Planned::is_empty) stay the way they are.
    ///
    /// Afterwards, this edit doesn't fit the files anymore.
    #[must_use = "dropping this cancels it"]
    pub fn run(&self, plan: &[Planned]) -> Running<run::Event, Done> {
        let mut changes = Vec::new();
        for (position, (album, planned)) in self.albums.iter().zip(plan).enumerate() {
            if planned.is_empty() {
                continue;
            }
            let found = &album.found;
            let retagged = planned.retagged.iter();
            let songs = retagged.clone().map(|(song, tags)| run::Song {
                source: found.songs[*song].path.clone(),
                stamp: found.songs[*song].stamp,
                tags: tags.clone(),
            });
            let before = retagged
                .clone()
                .map(|(song, _)| found.songs[*song].tags.clone());
            let paths = retagged.map(|(song, _)| {
                let path = album.songs[*song].path.clone();
                (path, found.songs[*song].stamp)
            });
            let files = paths.clone().enumerate().map(|(song, (path, _))| NewFile {
                path,
                content: Content::Song(song, None),
            });
            let change = Exchange {
                album: run::Album {
                    title: found.title(),
                    songs: songs.collect(),
                    files: files.collect(),
                    written: planned.written.clone(),
                    replaced: planned.replaced.clone(),
                    retagged: paths.collect(),
                    ..run::Album::default()
                },
                before: before.collect(),
                witness: (album.songs[0].path.clone(), found.songs[0].stamp),
                was: Vec::new(),
            };
            changes.push((position, change));
        }
        let engine = self.engine.clone();
        let lock = Arc::clone(&self.lock);
        Running::start(move |report, cancel| {
            let done = engine.exchange(changes, report, cancel);
            drop(lock);
            done
        })
    }

    /// Looks again for whatever depends on the release of an album. Put the result in
    /// its place.
    ///
    /// # Panics
    ///
    /// If `album` isn't a position in [`albums`](Self::albums).
    #[must_use = "dropping this cancels it"]
    pub fn details(&self, album: usize) -> Running<Event, Album> {
        let mut album = self.albums[album].clone();
        let engine = self.engine.clone();
        Running::start(move |_, cancel| {
            let client = engine.client(cancel, false)?;
            details(&mut Online::new(&client, &web(cancel)), &mut album)?;
            Ok(album)
        })
    }

    /// Looks for the release of an album by hand. `text` can be a link or words to
    /// search for. Put the result in the album's place.
    ///
    /// # Panics
    ///
    /// If `album` isn't a position in [`albums`](Self::albums).
    #[must_use = "dropping this cancels it"]
    pub fn look_up(&self, album: usize, text: String) -> Running<Event, Album> {
        let mut album = self.albums[album].clone();
        let engine = self.engine.clone();
        Running::start(move |_, cancel| {
            let client = engine.client(cancel, false)?;
            let matches = find_text(&client, &album.found.files, &text, &engine.preferences())?;
            album.found.set_matches(matches);
            album.wants_release = true;
            details(&mut Online::new(&client, &web(cancel)), &mut album)?;
            Ok(album)
        })
    }
}

/// What can still be undone, until Recension is closed.
#[derive(Clone, Debug, Default)]
pub struct History {
    /// The latest change comes last.
    changes: Vec<Undo>,
}

impl History {
    /// Remembers a change, unless nothing has happened.
    pub fn add(&mut self, undo: Undo) {
        if !undo.is_empty() {
            self.changes.push(undo);
        }
    }

    /// What to undo next.
    #[must_use]
    pub fn last(&self) -> Option<&Undo> {
        self.changes.last()
    }

    /// Notes that the [last](Self::last) change has been undone, with this result.
    pub fn undone(&mut self, done: &Done) {
        self.changes.pop();
        // The files are the same as before that change, except that they're newer.
        let renew = |(path, stamp): &mut (PathBuf, Stamp)| {
            if let Some(new) = done.renewed.get(&(path.clone(), *stamp)) {
                *stamp = *new;
            }
        };
        for change in self.changes.iter_mut().flat_map(|undo| &mut undo.changes) {
            renew(&mut change.witness);
            let album = &mut change.album;
            for (song, state) in album.songs.iter_mut().zip(&mut album.retagged) {
                renew(state);
                song.stamp = state.1;
            }
            album.replaced.iter_mut().for_each(renew);
        }
    }
}

/// Reads an image file that should become a cover.
///
/// # Errors
///
/// If it's not an image that players can show.
pub fn read_cover(path: &Path) -> Result<Cover, String> {
    let read = || {
        let file = File::open(path)?;
        let state = stamp(&file.metadata()?);
        let mut content = Vec::new();
        file.take(MOST_BYTES).read_to_end(&mut content)?;
        Ok::<_, io::Error>((content, state))
    };
    let (content, state) = read().map_err(|error| about(path, error))?;
    picture::decode(&content).map_err(|error| about(path, error))?;
    Ok(Cover {
        extension: picture::extension(&content).ok_or_else(|| about(path, "unknown format"))?,
        content: Arc::new(content),
        origin: CoverOrigin::File(path.to_owned(), state),
    })
}

/// Reads a file with lyrics.
///
/// # Errors
///
/// If it can't be read, or its encoding isn't clear.
pub fn read_lyrics(path: &Path) -> Result<String, String> {
    let content = fs::read(path).map_err(|error| about(path, error))?;
    lyrics::read(&content).ok_or_else(|| about(path, "its encoding isn't clear"))
}

/// Adds the tags that are only in a place where most programs don't look.
fn add(tags: &mut Tags, stray: &Tags) {
    for entry in stray.entries() {
        if let Entry::Field { name, value } = entry {
            tags.push(name.clone(), value.clone());
        }
    }
}

fn song(folders: &Folders<'_>, track: &LibraryTrack) -> album::Song {
    let path = &track.track.path;
    let is_link = fs::symlink_metadata(folders.root.join(path)).is_ok_and(|it| it.is_symlink());
    album::Song {
        path: path.clone(),
        tags: track.track.tags.clone(),
        lyrics: track
            .lyrics
            .iter()
            .map(|path| (path.clone(), folders.stamp(path)))
            .collect(),
        lacks_lyrics: track
            .problems
            .iter()
            .any(|problem| problem.kind() == ProblemKind::Lyrics),
        obstacle: if is_link {
            Some("it's a link to another file, so its tags stay the way they are".to_owned())
        } else {
            unsupported(&track.track.audio)
        },
    }
}

fn unsupported(audio: &Audio) -> Option<String> {
    let codec = audio.codec;
    match codec {
        Codec::Flac
        | Codec::Alac
        | Codec::Mp3
        | Codec::Aac
        | Codec::Opus
        | Codec::Vorbis
        | Codec::Speex => None,
        Codec::Pcm | Codec::WavPack | Codec::MonkeysAudio | Codec::Dsd | Codec::Musepack => {
            Some(format!("we can't write the tags of {codec} files"))
        }
    }
}

/// Finds what the albums lack. Returns `false` if cancelled.
fn look_up_all<T: BlockingTransport + 'static, W: Transport>(
    client: &Client<'_, T>,
    web: &Web<'_, W>,
    albums: &mut [Album],
    preferences: &Preferences,
    report: impl Fn(Event),
) -> bool {
    let mut online = Online::new(client, web);
    let total = albums.len();
    for (done, album) in albums.iter_mut().enumerate() {
        let title = album.found.title();
        report(Event::LookingUp { done, total, title });
        let mut failure = None;
        if album.wants_release || album.wants_cover() && album.found.cover.is_none() {
            // That's lost with the new releases.
            let is_confirmed = album.found.is_confirmed;
            match find(client, &album.found.files, preferences) {
                Ok(matches) => album.found.set_matches(matches),
                Err(MusicBrainzError::Cancelled) => return false,
                Err(error) => failure = Some(format!("couldn't look for the release: {error}")),
            }
            album.found.is_confirmed = is_confirmed && album.found.release.is_some();
        }
        if details(&mut online, album).is_err() {
            return false;
        }
        album.found.unanswered.extend(failure);
    }
    true
}

/// The only error is that someone has cancelled it.
fn details<T: BlockingTransport + 'static, W: Transport>(
    online: &mut Online<'_, '_, T, W>,
    album: &mut Album,
) -> Result<(), MusicBrainzError> {
    album.found.unanswered.clear();
    if album.wants_release {
        online.credits(&mut album.found)?;
    }
    if album.wants_cover() && album.is_release_clear() {
        online.cover(&mut album.found)?;
    }
    if album.fixes.contains(&ProblemKind::Lyrics) {
        let songs = album.songs.iter();
        let lacks: Vec<_> = songs.map(|song| song.lacks_lyrics).collect();
        online.lyrics(&mut album.found, |song| lacks[song])?;
    }
    album.use_found();
    Ok(())
}

#[cfg(test)]
mod tests;
