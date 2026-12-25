//! Brings new albums into the library.
//!
//! 1. [`Engine::open_import`] reads folders with new music.
//! 2. [`Import::find_releases`] finds out which releases the albums are. It also looks
//!    for lyrics and covers.
//! 3. Someone looks at each [`Album`], and answers its questions.
//! 4. [`Import::plan`] shows every file that would get into the library.
//! 5. [`Import::run`] does it, for all albums without open questions.
//!
//! Before the last step, nothing changes. The originals only ever go to the trash, and
//! only if a setting says so.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::{io, thread};

use recension_core::file::{FileKind, is_cover};
use recension_core::import::{self as rules, Content, NewAlbum, OnDuplicate, Present};
use recension_core::library::{Library, LibraryTrack, Unreadable};
use recension_core::lyrics::{self, Decision, Otherwise, decide};
use recension_core::tags::{Entry, Key};
use recension_core::text::printable;
use recension_index::{Index, Stamp};
use recension_match::pick::Verdict;
use recension_match::{Credits, Files as Described, Matches, Preferences};
use recension_musicbrainz::api::transport::BlockingTransport;
use recension_musicbrainz::{Client, Error as MusicBrainzError};
use recension_web::{Client as Web, Error as WebError, Transport};

use crate::files::{Disk, Files};
use crate::matching::{find, find_text};
use crate::scan::{self, Options};
use crate::target::{Folder, lock};
use crate::{Engine, Running, real_path};

mod album;
pub mod run;

pub use album::{Album, Cover, CoverOrigin, Lyrics, Question, Song};

/// Why nothing can be imported. Nothing has changed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// Another import is in progress.
    #[error("another import is in progress")]
    Busy,
    /// The folder for prepared files can't be used.
    #[error("couldn't use the folder {}: {error}", folder.display())]
    WorkFolder {
        /// The folder.
        folder: PathBuf,
        /// What the system said.
        error: io::Error,
    },
    /// The new music is in the library already, or the other way round.
    #[error("{} shares a folder with the library, so there's nothing to import", .0.display())]
    InsideLibrary(PathBuf),
    /// This can't be read, or isn't a folder.
    #[error("couldn't read the folder {}: {error}", folder.display())]
    Unreadable {
        /// The folder.
        folder: PathBuf,
        /// What the system said.
        error: io::Error,
    },
    /// There's nothing to import.
    #[error("there's no music in there")]
    NoMusic,
}

/// What's happening while we get to know the new music.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// Scanning the library.
    Library(scan::Event),
    /// Reading the new files.
    Reading(scan::Event),
    /// About to look for an album online, and for its lyrics and cover.
    LookingUp {
        /// How many came before this one.
        done: usize,
        /// How many there are.
        total: usize,
        /// Its title or folder.
        title: String,
    },
}

/// New music, and what someone decided about it. Until this is dropped, no one else can
/// import anything.
#[derive(Debug)]
pub struct Import {
    /// The albums.
    pub albums: Vec<Album>,
    /// Music that can't be read. It won't be imported.
    pub unreadable: Vec<Unreadable>,
    /// Originals from an interrupted import that should be in the trash, and why they
    /// aren't.
    pub kept_originals: Vec<(PathBuf, String)>,
    /// All files in the chosen folders that aren't music.
    others: Vec<PathBuf>,
    engine: Engine,
    library: Library,
    stamps: HashMap<PathBuf, Stamp>,
    /// Open and locked.
    lock: Arc<File>,
}

/// What an [`Import`] would do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// What happens to each album, by its position in [`Import::albums`].
    pub albums: Vec<Planned>,
    /// Files that stay where they are, because they aren't music, lyrics or covers.
    pub left_out: Vec<PathBuf>,
    /// The space in the library.
    pub library: Space,
    /// The space for prepared files. It gets free again after each album.
    pub work: Space,
}

/// What would happen to one album.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Planned {
    /// Whether it gets into the library.
    pub status: Status,
    /// The files that it would have there.
    pub plan: rules::Plan,
    /// The new files are made from this.
    pub content: NewAlbum,
}

/// Whether an album gets into the library.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// Yes.
    Ready,
    /// Someone doesn't want it.
    Skipped,
    /// Someone has to decide these first.
    Undecided(Vec<Question>),
    /// It's not possible, for the reasons in its plan.
    Impossible,
}

/// Space on a disk, in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Space {
    /// About how much the new files need.
    pub needed: u64,
    /// How much there is, if the system says so.
    pub free: Option<u64>,
}

impl Space {
    /// Whether it won't fit.
    #[must_use]
    pub fn is_short(self) -> bool {
        self.free.is_some_and(|free| free < self.needed)
    }
}

impl Engine {
    /// Reads the music in these folders, without going online. First, this finishes an
    /// interrupted import, if there is one.
    ///
    /// The result is `None` if cancelled.
    #[must_use = "dropping this cancels it"]
    pub fn open_import(&self, folders: Vec<PathBuf>) -> Running<Event, Option<Import>> {
        let engine = self.clone();
        Running::start(move |report, cancel| engine.read_import(&folders, report, cancel))
    }

    /// Whether an import was interrupted, and a part of an album may be in the library.
    /// The next import finishes it, or [`finish_import`](Self::finish_import).
    ///
    /// # Errors
    ///
    /// If the index can't be read.
    pub fn has_unfinished_import(&self) -> Result<bool, crate::Error> {
        Ok(!self.open_index()?.arriving()?.is_empty())
    }

    /// Finishes an interrupted import. Returns originals that should be in the trash,
    /// and why they aren't.
    #[must_use = "dropping this cancels it"]
    pub fn finish_import(&self) -> Running<scan::Event, Vec<(PathBuf, String)>> {
        let engine = self.clone();
        Running::start(move |report, cancel| {
            let _lock = engine.lock_import()?;
            let mut index = engine.open_index()?;
            engine.scan_and_finish(&mut index, report, cancel)
        })
    }

    /// Gives up on an interrupted import that can't be finished. What's in the library
    /// already goes to the trash. An album that it replaced is in there as well.
    ///
    /// # Errors
    ///
    /// If that's not possible.
    pub fn give_up_import(&self) -> Result<(), crate::Error> {
        let _lock = self.lock_import()?;
        let [_, work, library] = self.import_folders();
        Ok(run::give_up(&mut self.open_index()?, &work, &library)?)
    }

    /// Whoever wants to change the library needs this first.
    pub(crate) fn lock_import(&self) -> Result<Arc<File>, Error> {
        let folder = &self.config.import;
        let lock = fs::create_dir_all(folder).and_then(|()| lock(folder));
        let lock = lock.map_err(|error| Error::WorkFolder {
            folder: folder.clone(),
            error,
        })?;
        lock.map(Arc::new).ok_or(Error::Busy)
    }

    /// The originals, the prepared files, and the library.
    pub(crate) fn import_folders(&self) -> [Folder; 3] {
        let home = Some(self.config.data.clone());
        let work = self.config.import.clone();
        [PathBuf::from("/"), work, self.config.library.clone()]
            .map(|folder| Folder::new(folder, home.clone()))
    }

    /// Puts these albums into the library, or exchanges files that are already there.
    /// This may only happen after [`scan_and_finish`](Self::scan_and_finish), with the
    /// same lock.
    pub(crate) fn change_library(
        &self,
        albums: &[run::Album],
        prepare: &impl run::Prepare,
        report: impl FnMut(run::Event),
        cancel: &AtomicBool,
    ) -> Result<run::Summary, crate::Error> {
        let library = &self.config.library;
        // While it's open, the disk can't be unmounted by accident.
        let opened = File::open(library).map_err(run::Error::NoLibrary)?;
        let expected = opened.metadata().map_err(run::Error::NoLibrary)?;
        let check = || {
            let now = library.metadata()?;
            if (now.dev(), now.ino()) == (expected.dev(), expected.ino()) {
                return Ok(());
            }
            Err(io::Error::other("there's something else in its place"))
        };
        let [sources, work, library] = self.import_folders();
        let run = run::Run {
            sources: &sources,
            work: &work,
            library: &library,
            prepare,
            threads: thread::available_parallelism().map_or(1, Into::into),
        };
        Ok(run.run(albums, &mut self.open_index()?, check, report, cancel)?)
    }

    /// The scan comes first, because it notices if the library isn't mounted.
    pub(crate) fn scan_and_finish(
        &self,
        index: &mut Index,
        report: impl FnMut(scan::Event),
        cancel: &AtomicBool,
    ) -> Result<Vec<(PathBuf, String)>, crate::Error> {
        let disk = Disk::new(self.config.library.clone());
        if scan::scan(&disk, index, Options::default(), report, cancel)?.cancelled {
            return Ok(Vec::new());
        }
        let [sources, work, library] = self.import_folders();
        Ok(run::finish(index, &sources, &work, &library)?)
    }

    fn read_import(
        &self,
        folders: &[PathBuf],
        report: &dyn Fn(Event),
        cancel: &AtomicBool,
    ) -> Result<Option<Import>, crate::Error> {
        let is_cancelled = || cancel.load(std::sync::atomic::Ordering::Relaxed);
        let folders = separate(folders, &self.config.library)?;
        let lock = self.lock_import()?;
        let mut index = self.open_index()?;
        let kept_originals =
            self.scan_and_finish(&mut index, |event| report(Event::Library(event)), cancel)?;
        if is_cancelled() {
            return Ok(None);
        }

        let mut import = Import {
            albums: Vec::new(),
            unreadable: Vec::new(),
            kept_originals,
            others: Vec::new(),
            engine: self.clone(),
            library: self.library()?,
            stamps: index.stamps()?,
            lock,
        };
        for folder in &folders {
            let report = |event| report(Event::Reading(event));
            if !import.read_folder(folder, report, cancel)? {
                return Ok(None);
            }
        }
        if import.albums.is_empty() && import.unreadable.is_empty() {
            return Err(Error::NoMusic.into());
        }
        Ok(Some(import))
    }
}

/// Resolves links, and drops folders inside of others. None may overlap with the
/// library.
fn separate(folders: &[PathBuf], library: &Path) -> Result<Vec<PathBuf>, Error> {
    let library = real_path(library);
    let mut separate: Vec<PathBuf> = Vec::new();
    let mut folders: Vec<_> = folders.iter().map(|folder| real_path(folder)).collect();
    folders.sort();
    for folder in folders {
        if folder.starts_with(&library) || library.starts_with(&folder) {
            return Err(Error::InsideLibrary(folder));
        }
        // Folders come right after the ones around them, or after others in there.
        if !separate.iter().any(|other| folder.starts_with(other)) {
            separate.push(folder);
        }
    }
    Ok(separate)
}

pub(crate) fn web(cancel: &AtomicBool) -> Web<'_> {
    Web {
        transport: recension_web::connect(),
        cancel,
    }
}

impl Import {
    /// The library that the albums get into.
    #[must_use]
    pub const fn library(&self) -> &Library {
        &self.library
    }

    /// Uses these settings from now on, for the names and the originals.
    ///
    /// # Panics
    ///
    /// If they have another library.
    pub fn use_settings(&mut self, engine: &Engine) {
        assert_eq!(engine.config.library, self.engine.config.library);
        self.engine = engine.clone();
    }

    /// Adds all albums in a folder. Returns `false` if cancelled.
    fn read_folder(
        &mut self,
        folder: &Path,
        report: impl FnMut(scan::Event),
        cancel: &AtomicBool,
    ) -> Result<bool, crate::Error> {
        let disk = Disk::new(folder.to_owned());
        let mut index = Index::in_memory()?;
        let scan = scan::scan(&disk, &mut index, Options::default(), report, cancel);
        let scan = scan.map_err(|error| match error {
            scan::Error::NoLibrary(error) => Error::Unreadable {
                folder: folder.to_owned(),
                error,
            }
            .into(),
            error => crate::Error::from(error),
        })?;
        if scan.cancelled {
            return Ok(false);
        }
        for (path, error) in scan.unreadable_folders {
            self.unreadable.push(Unreadable {
                path: folder.join(path),
                error,
            });
        }

        let stamps = index.stamps()?;
        let mut everything = index.load()?;
        for track in &mut everything.tracks {
            if track.audio.has_stray_id3 {
                let mut content = Vec::new();
                let stray = disk
                    .open(&track.path)
                    .and_then(|mut file| file.read_to_end(&mut content))
                    .map_err(recension_tags::Error::from)
                    .and_then(|_| recension_tags::stray_tags(&content));
                // If they're damaged, only the normal ones count.
                for entry in stray.unwrap_or_default().entries() {
                    if let Entry::Field { name, value } = entry {
                        track.tags.push(name.clone(), value.clone());
                    }
                }
            }
        }
        for unreadable in &everything.unreadable {
            self.unreadable.push(Unreadable {
                path: folder.join(&unreadable.path),
                error: unreadable.error.clone(),
            });
        }
        let others = everything.other_files.clone();
        self.others
            .extend(others.iter().map(|path| folder.join(path)));
        let library = Library::new(everything.tracks, everything.other_files, Vec::new());
        for album in library.albums() {
            let new = Folders {
                root: folder,
                disk: &disk,
                stamps: &stamps,
                others: &others,
                wants_covers: true,
            };
            self.albums.push(new.read(&library, album));
        }
        Ok(true)
    }

    /// Finds out which releases the albums are, and looks for lyrics and covers. Leaves
    /// out skipped albums, and those that have a release already. The result replaces [`albums`](Self::albums), and it's `None`
    /// if cancelled.
    #[must_use = "dropping this cancels it"]
    pub fn find_releases(&self) -> Running<Event, Option<Vec<Album>>> {
        let mut albums = self.albums.clone();
        let engine = self.engine.clone();
        Running::start(move |report, cancel| {
            let client = engine.client(cancel, false)?;
            let web = web(cancel);
            let is_done = look_up_all(&client, &web, &mut albums, &engine.preferences(), report);
            Ok(is_done.then_some(albums))
        })
    }

    /// Looks again for whatever depends on the release of an album: its credits, and
    /// lyrics and a cover if it has none of its own. Put the result in its place.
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
            Online::new(&client, &web(cancel)).details(&mut album)?;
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
            let matches = find_text(&client, &album.files, &text, &engine.preferences())?;
            album.set_matches(matches);
            Online::new(&client, &web(cancel)).details(&mut album)?;
            Ok(album)
        })
    }

    /// What would happen, with everything that was decided until now.
    #[must_use]
    pub fn plan(&self) -> Plan {
        let naming = self.engine.config.naming();
        let mut present = Present::new(&self.library, self.stamps.keys().cloned());
        let mut plan = Plan {
            albums: Vec::new(),
            left_out: Vec::new(),
            library: Space::default(),
            work: Space::default(),
        };
        let mut used = HashSet::new();
        for album in &self.albums {
            let content = album.finished();
            let files = rules::plan(&content, &naming, &present, &album.answers);
            let place = files.questions.iter();
            let place = place.filter(|question| !question.is_answered(&album.answers));
            let mut questions = album.questions();
            questions.extend(place.cloned().map(Question::Place));
            let is_duplicate = files
                .questions
                .iter()
                .any(|question| matches!(question, rules::Question::Duplicate(_)));
            let is_unwanted = is_duplicate && album.answers.duplicate == Some(OnDuplicate::Skip);
            let status = if album.is_skipped || is_unwanted {
                Status::Skipped
            } else if !questions.is_empty() {
                Status::Undecided(questions)
            } else if !files.problems.is_empty() || files.files.is_empty() {
                Status::Impossible
            } else {
                Status::Ready
            };
            if status == Status::Ready {
                present.add(&files);
                let size = size(album, &files);
                plan.library.needed += size;
                plan.work.needed = plan.work.needed.max(size);
                used.extend(album.originals().into_iter().map(|(path, _)| path));
            }
            plan.albums.push(Planned {
                status,
                plan: files,
                content,
            });
        }
        let others = self.others.iter();
        plan.left_out = others
            .filter(|path| !used.contains(*path))
            .cloned()
            .collect();
        plan.library.free = free_space(&self.engine.config.library);
        plan.work.free = free_space(&self.engine.config.import);
        plan
    }

    /// Imports the albums that are ready. The positions in its events and results are
    /// those in [`albums`](Self::albums).
    ///
    /// The plan has to be for this import, with the same decisions.
    #[must_use = "dropping this cancels it"]
    pub fn run(&self, plan: &Plan) -> Running<run::Event, run::Summary> {
        let mut positions = Vec::new();
        let mut albums = Vec::new();
        let trash_originals = self.engine.config.trash_originals;
        for (position, planned) in plan.albums.iter().enumerate() {
            if planned.status != Status::Ready {
                continue;
            }
            let album = &self.albums[position];
            let songs = album.songs.iter().zip(&planned.content.songs);
            let songs = songs.map(|(song, new)| run::Song {
                source: song.path.clone(),
                stamp: song.stamp,
                tags: new.tags.clone(),
            });
            let replaced = planned.plan.replaced.iter().map(|path| {
                let stamp = self.stamps.get(path).copied();
                // An unknown one never fits, so nothing would be replaced.
                (path.clone(), stamp.unwrap_or(Stamp::UNKNOWN))
            });
            positions.push(position);
            albums.push(run::Album {
                title: album.title(),
                songs: songs.collect(),
                cover: album.cover.as_ref().map(|cover| Arc::clone(&cover.content)),
                files: planned.plan.files.clone(),
                written: Vec::new(),
                replaced: replaced.collect(),
                retagged: Vec::new(),
                originals: if trash_originals {
                    album.originals()
                } else {
                    Vec::new()
                },
            });
        }

        let engine = self.engine.clone();
        let lock = Arc::clone(&self.lock);
        Running::start(move |report, cancel| {
            let report = |event: run::Event| report(event.with_album(|album| positions[album]));
            let mut summary = engine.change_library(&albums, &run::Codecs, report, cancel)?;
            for album in &mut summary.imported {
                *album = positions[*album];
            }
            for (album, _) in &mut summary.failures {
                *album = positions[*album];
            }
            drop(lock);
            Ok(summary)
        })
    }
}

/// About how large the files will be. Compressed ones usually get smaller than this.
fn size(album: &Album, plan: &rules::Plan) -> u64 {
    let sizes = plan.files.iter().map(|file| match file.content {
        Content::Song(song, conversion) => {
            let Song { stamp, audio, .. } = &album.songs[song];
            let Some(to) = conversion else {
                return stamp.size;
            };
            let rates = (
                u64::from(to.sample_rate),
                u64::from(audio.sample_rate.max(1)),
            );
            let depths = (
                u64::from(to.bit_depth),
                u64::from(audio.bit_depth.unwrap_or(to.bit_depth).max(1)),
            );
            stamp.size * rates.0 * depths.0 / (rates.1 * depths.1)
        }
        Content::Lyrics(_) => 0,
        Content::Cover => album
            .cover
            .as_ref()
            .map_or(0, |cover| cover.content.len() as u64),
    });
    sizes.sum()
}

fn free_space(folder: &Path) -> Option<u64> {
    let disk = rustix::fs::statvfs(folder).ok()?;
    disk.f_bavail.checked_mul(disk.f_frsize)
}

/// Where the files of new albums are.
pub(crate) struct Folders<'a> {
    pub(crate) root: &'a Path,
    pub(crate) disk: &'a Disk,
    pub(crate) stamps: &'a HashMap<PathBuf, Stamp>,
    /// All files that aren't music.
    pub(crate) others: &'a [PathBuf],
    /// Whether to read the covers.
    pub(crate) wants_covers: bool,
}

impl Folders<'_> {
    pub(crate) fn stamp(&self, path: &Path) -> Stamp {
        self.stamps.get(path).copied().unwrap_or(Stamp::UNKNOWN)
    }

    pub(crate) fn content(&self, path: &Path) -> io::Result<Vec<u8>> {
        let mut content = Vec::new();
        self.disk.open(path)?.read_to_end(&mut content)?;
        Ok(content)
    }

    pub(crate) fn read(&self, library: &Library, album: &recension_core::library::Album) -> Album {
        let tracks = &library.tracks()[album.tracks.clone()];
        let mut warnings = Vec::new();
        let songs = tracks.iter().map(|track| self.song(track, &mut warnings));
        let songs = songs.collect();
        let cover = if self.wants_covers {
            self.cover(album, tracks, &mut warnings)
        } else {
            None
        };
        Album {
            folder: if album.folder.as_os_str().is_empty() {
                // Joining an empty path would add a slash.
                self.root.to_owned()
            } else {
                self.root.join(&album.folder)
            },
            songs,
            files: Described::new(tracks.iter().map(|track| &track.track)),
            matches: Matches {
                candidates: Vec::new(),
                verdict: Verdict::NoMatch,
            },
            release: None,
            is_confirmed: false,
            credits: Credits::default(),
            cover,
            warnings,
            unanswered: Vec::new(),
            kept: Default::default(),
            removed: Default::default(),
            answers: rules::Answers::default(),
            is_skipped: false,
        }
    }

    fn song(&self, track: &LibraryTrack, warnings: &mut Vec<String>) -> Song {
        let mut texts: Vec<_> = track
            .track
            .tags
            .all(Key::Lyrics)
            .map(str::to_owned)
            .collect();
        let mut lyrics_files = Vec::new();
        for path in &track.lyrics {
            let content = self.content(path).map_err(|error| error.to_string());
            let text = content
                .and_then(|text| lyrics::read(&text).ok_or("its encoding isn't clear".to_owned()));
            match text {
                Ok(text) => {
                    texts.push(text);
                    lyrics_files.push((self.root.join(path), self.stamp(path)));
                }
                Err(error) => warnings.push(about(path, error)),
            }
        }
        Song {
            path: self.root.join(&track.track.path),
            stamp: self.stamp(&track.track.path),
            audio: track.track.audio.clone(),
            tags: track.track.tags.clone(),
            lyrics_files,
            lyrics: match decide(texts.iter().map(String::as_str)) {
                Decision::Use(text) | Decision::LookUp(Otherwise::Use(text)) => Lyrics::Own(text),
                Decision::LookUp(Otherwise::Nothing) => Lyrics::None,
                Decision::LookUp(Otherwise::Ask(texts)) => Lyrics::Ask(texts),
            },
        }
    }

    /// The first image that works.
    fn cover(
        &self,
        album: &recension_core::library::Album,
        tracks: &[LibraryTrack],
        warnings: &mut Vec<String>,
    ) -> Option<Cover> {
        let mut files: Vec<_> = album.covers.iter().collect();
        // Downloads often have other names for it.
        let images = self.others.iter().filter(|path| {
            path.parent() == Some(&album.folder) && FileKind::of(path) == FileKind::Image
        });
        let images: Vec<_> = images.filter(|path| !is_cover(path)).collect();
        let says_so = |path: &&PathBuf| {
            let name = path.file_stem().unwrap_or_default().to_string_lossy();
            let name = name.to_lowercase();
            name.contains("front") || name.contains("cover") && !name.contains("back")
        };
        if let [image] = images[..] {
            files.push(image);
        } else {
            files.extend(images.into_iter().filter(says_so));
        }

        let mut use_image = |path: &Path, content: Vec<u8>, origin| {
            if let Err(error) = recension_codec::picture::decode(&content) {
                warnings.push(about(path, error));
                return None;
            }
            Some(Cover {
                extension: recension_codec::picture::extension(&content)?,
                content: Arc::new(content),
                origin,
            })
        };
        for path in files {
            if let Ok(content) = self.content(path) {
                let origin = CoverOrigin::File(self.root.join(path), self.stamp(path));
                let cover = use_image(path, content, origin);
                if cover.is_some() {
                    return cover;
                }
            }
        }
        let song = tracks.iter().find(|track| track.track.audio.has_picture)?;
        let path = &song.track.path;
        let file = self.disk.open(path).ok()?;
        let content = recension_tags::read_cover(file).ok()??;
        use_image(path, content, CoverOrigin::Song(self.root.join(path)))
    }
}

pub(crate) fn about(path: &Path, error: impl std::fmt::Display) -> String {
    format!("{}: {error}", printable(&path.to_string_lossy()))
}

/// Finds releases, credits, lyrics and covers for all albums. Returns `false` if
/// cancelled. Without an answer, an album keeps what it has.
fn look_up_all<T: BlockingTransport + 'static, W: Transport>(
    client: &Client<'_, T>,
    web: &Web<'_, W>,
    albums: &mut [Album],
    preferences: &Preferences,
    report: impl Fn(Event),
) -> bool {
    let mut online = Online::new(client, web);
    let is_new = |album: &Album| {
        !album.is_skipped && !album.is_confirmed && album.matches.candidates.is_empty()
    };
    let total = albums.iter().filter(|album| is_new(album)).count();
    let wanted = albums.iter_mut().filter(|album| is_new(album));
    for (done, album) in wanted.enumerate() {
        let title = album.title();
        report(Event::LookingUp { done, total, title });
        let mut failure = None;
        match find(client, &album.files, preferences) {
            Ok(matches) => album.set_matches(matches),
            Err(MusicBrainzError::Cancelled) => return false,
            Err(error) => failure = Some(format!("couldn't look for the release: {error}")),
        }
        if online.details(album).is_err() {
            return false;
        }
        album.unanswered.extend(failure);
    }
    true
}

/// Asks for what depends on the release.
pub(crate) struct Online<'a, 'b, T: BlockingTransport, W: Transport> {
    client: &'a Client<'b, T>,
    web: &'a Web<'b, W>,
    /// The answer to all questions about lyrics, once a server has failed.
    no_lyrics: Option<String>,
    no_covers: Option<String>,
}

impl<'a, 'b, T: BlockingTransport + 'static, W: Transport> Online<'a, 'b, T, W> {
    pub(crate) const fn new(client: &'a Client<'b, T>, web: &'a Web<'b, W>) -> Self {
        Self {
            client,
            web,
            no_lyrics: None,
            no_covers: None,
        }
    }

    /// See [`Import::details`]. The only error is that someone has cancelled it.
    fn details(&mut self, album: &mut Album) -> Result<(), MusicBrainzError> {
        album.unanswered.clear();
        self.credits(album)?;
        self.cover(album)?;
        self.lyrics(album, |_| true)
    }

    pub(crate) fn credits(&self, album: &mut Album) -> Result<(), MusicBrainzError> {
        let id = album
            .candidate()
            .map(|candidate| candidate.release.id.parse());
        let Some(Ok(id)) = id else {
            return Ok(());
        };
        match self.client.credits(id) {
            Ok(credits) => album.credits = credits.unwrap_or_default(),
            Err(MusicBrainzError::Cancelled) => return Err(MusicBrainzError::Cancelled),
            Err(error) => {
                let line = format!("couldn't look for credits and genres: {error}");
                album.unanswered.push(line);
            }
        }
        Ok(())
    }

    pub(crate) fn cover(&mut self, album: &mut Album) -> Result<(), MusicBrainzError> {
        let is_online = |cover: &Cover| {
            matches!(
                cover.origin,
                CoverOrigin::Release | CoverOrigin::OtherEdition
            )
        };
        album.cover.take_if(|cover| is_online(cover));
        let Some(candidate) = album.candidate().filter(|_| album.cover.is_none()) else {
            return Ok(());
        };
        let (id, group) = (&candidate.release.id, &candidate.release.group);
        let found = match &self.no_covers {
            Some(error) => Err(error.clone()),
            None => match self.web.cover(id, group) {
                Ok(cover) => Ok(cover),
                Err(WebError::Cancelled) => return Err(MusicBrainzError::Cancelled),
                Err(error) => Err(self.no_covers.insert(error.to_string()).clone()),
            },
        };
        let image = match found {
            Ok(None) => return Ok(()),
            Ok(Some(found)) => {
                let extension = recension_codec::picture::extension(&found.content);
                let result = recension_codec::picture::decode(&found.content);
                let result = result.map_err(|error| error.to_string());
                result.map(|_| Cover {
                    extension: extension.expect("it can be decoded"),
                    content: Arc::new(found.content),
                    origin: if found.is_exact {
                        CoverOrigin::Release
                    } else {
                        CoverOrigin::OtherEdition
                    },
                })
            }
            Err(error) => Err(error),
        };
        match image {
            Ok(cover) => album.cover = Some(cover),
            Err(error) => {
                let line = format!("couldn't look for a cover: {error}");
                album.unanswered.push(line);
            }
        }
        Ok(())
    }

    pub(crate) fn lyrics(
        &mut self,
        album: &mut Album,
        is_wanted: impl Fn(usize) -> bool,
    ) -> Result<(), MusicBrainzError> {
        let mut unanswered = 0;
        for position in (0..album.songs.len()).filter(|&song| is_wanted(song)) {
            let song = &album.songs[position];
            if matches!(&song.lyrics, Lyrics::Own(text) if lyrics::has_timestamps(text)) {
                continue;
            }
            let tags = album.tags(position);
            let (Some(artist), Some(title)) = (tags.first(Key::Artist), tags.first(Key::Title))
            else {
                continue;
            };
            if self.no_lyrics.is_some() {
                unanswered += 1;
                continue;
            }
            let found = self.web.lyrics(&recension_web::Song {
                artist,
                title,
                isrc: tags.first(Key::Isrc),
                length: song.audio.duration,
            });
            match found {
                Ok(Some(text)) => album.songs[position].lyrics = Lyrics::Online(text),
                Ok(None) => {}
                Err(WebError::Cancelled) => return Err(MusicBrainzError::Cancelled),
                Err(error) => {
                    self.no_lyrics = Some(error.to_string());
                    unanswered += 1;
                }
            }
        }
        if let Some(error) = self.no_lyrics.as_ref().filter(|_| unanswered > 0) {
            let songs = recension_core::text::count(unanswered, "song");
            let line = format!("couldn't look for lyrics of {songs}: {error}");
            album.unanswered.push(line);
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests;
