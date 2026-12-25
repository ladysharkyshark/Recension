//! Everything Recension does. The CLI and the GUI only call this.
//!
//! [`Engine`] is the way in. Only an [`import`], an [`edit`] and [`mod@convert`] write to the
//! music library, and only what their plans say. Everything else changes no other files than
//! the index, the settings, the caches and the lossy copy.
#![forbid(unsafe_code)]

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};

pub use recension_core as core;
use recension_core::library::{CoverSource, Library};
use recension_index::Index;

pub mod config;
pub mod convert;
pub mod covers;
pub mod edit;
pub mod files;
pub mod import;
pub mod lossy;
pub mod matching;
mod pool;
pub mod scan;
pub mod target;
mod trash;

use config::{Config, FirstPage};
use covers::Covers;
use files::Disk;
use lossy::Prepared;
use scan::{Event, Options, Summary};

/// Why something didn't work.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The configuration is missing or wrong.
    #[error(transparent)]
    Config(#[from] config::Error),
    /// The index is unusable.
    #[error(transparent)]
    Index(#[from] recension_index::Error),
    /// The scan couldn't be done.
    #[error(transparent)]
    Scan(#[from] scan::Error),
    /// There's no plan for the lossy copy.
    #[error(transparent)]
    Lossy(#[from] lossy::Error),
    /// The lossy copy couldn't be finished.
    #[error(transparent)]
    Run(#[from] lossy::run::Error),
    /// Nothing can be imported right now.
    #[error(transparent)]
    Import(#[from] import::Error),
    /// Nothing can be edited right now.
    #[error(transparent)]
    Edit(#[from] edit::Error),
    /// The import couldn't be finished.
    #[error(transparent)]
    ImportRun(#[from] import::run::Error),
    /// The releases couldn't be found.
    #[error(transparent)]
    Matching(#[from] matching::Error),
    /// The folder for the index couldn't be created.
    #[error("couldn't create {}: {error}", path.display())]
    IndexFolder {
        /// The folder.
        path: PathBuf,
        /// What the system said.
        error: io::Error,
    },
    /// The index or the caches would end up between the music.
    #[error("Recension's own files can't be inside the music library: {}", .0.display())]
    InsideLibrary(PathBuf),
}

/// Works on one music library.
#[derive(Clone, Debug)]
pub struct Engine {
    config: Config,
}

impl Engine {
    /// Checks the configuration. Doesn't read or create anything yet.
    ///
    /// # Errors
    ///
    /// If Recension's own files would be inside the library, or if the lossy copy
    /// overlaps with either.
    pub fn new(config: Config) -> Result<Self, Error> {
        let library = real_path(&config.library);
        for own in [
            &config.index,
            &config.covers,
            &config.musicbrainz,
            &config.last_page,
            &config.import,
        ] {
            if real_path(own).starts_with(&library) {
                return Err(Error::InsideLibrary(own.clone()));
            }
        }
        if let Some(folder) = &config.lossy_copy {
            lossy::check_folder(&config, folder)?;
        }
        Ok(Self { config })
    }

    /// The settings.
    #[must_use]
    pub const fn config(&self) -> &Config {
        &self.config
    }

    /// The page to start with. This is never [`FirstPage::Last`], but whatever
    /// that was.
    #[must_use]
    pub fn first_page(&self) -> FirstPage {
        if self.config.first_page != FirstPage::Last {
            return self.config.first_page;
        }
        let name = fs::read_to_string(&self.config.last_page).unwrap_or_default();
        let mut pages = FirstPage::ALL.into_iter();
        pages
            .find(|&page| page != FirstPage::Last && page.name() == name)
            .unwrap_or_default()
    }

    /// Notes which page is open, if the settings say to start with the last one.
    ///
    /// # Errors
    ///
    /// If the note can't be written. Then an older page may come first.
    pub fn remember_page(&self, page: FirstPage) -> io::Result<()> {
        if self.config.first_page != FirstPage::Last {
            return Ok(());
        }
        if let Some(folder) = self.config.last_page.parent() {
            fs::create_dir_all(folder)?;
        }
        fs::write(&self.config.last_page, page.name())
    }

    /// The library as of the last scan. It's empty before the first one.
    ///
    /// This only uses the index, so it works while the library isn't mounted.
    ///
    /// # Errors
    ///
    /// If the index can't be read.
    pub fn library(&self) -> Result<Library, Error> {
        let everything = self.open_index()?.load()?;
        Ok(Library::new(
            everything.tracks,
            everything.other_files,
            everything.unreadable,
        ))
    }

    /// Whether nothing has been scanned yet.
    ///
    /// # Errors
    ///
    /// If the index can't be read.
    pub fn needs_first_scan(&self) -> Result<bool, Error> {
        Ok(self.open_index()?.is_empty()?)
    }

    /// The covers of the albums in `library`.
    ///
    /// # Errors
    ///
    /// If the index can't be read.
    pub fn covers(&self, library: &Library) -> Result<Covers, Error> {
        let mut all = self.open_index()?.stamps()?;
        let albums = library.albums().iter();
        let stamps = albums
            .flat_map(|album| library.cover_sources(album))
            .filter_map(|source| {
                let (CoverSource::File(path) | CoverSource::Embedded(path)) = source;
                all.remove_entry(&path)
            })
            .collect();
        let disk = Disk::new(self.config.library.clone());
        Ok(Covers::new(disk, self.config.covers.clone(), stamps))
    }

    /// Brings the index up to date, on its own thread.
    #[must_use = "dropping this cancels the scan"]
    pub fn scan(&self, options: Options) -> RunningScan {
        let engine = self.clone();
        Running::start(move |report, cancel| {
            let disk = Disk::new(engine.config.library.clone());
            let mut index = engine.open_index()?;
            Ok(scan::scan(&disk, &mut index, options, report, cancel)?)
        })
    }

    /// Scans the library, and works out what has to change in the lossy copy. This
    /// changes nothing in there, except that it cleans up after an interrupted run.
    ///
    /// The result is `None` if cancelled.
    #[must_use = "dropping this cancels it"]
    pub fn plan_lossy(&self) -> Running<Event, Option<Prepared>> {
        let engine = self.clone();
        Running::start(move |report, cancel| lossy::prepare(engine, report, cancel))
    }

    /// Scans the library, and finds the songs that aren't 16-bit FLAC files at 44.1 or
    /// 48 kHz yet. First, this finishes an interrupted import or conversion, if there is
    /// one. If there are `wanted` files, others don't matter.
    ///
    /// The result is `None` if cancelled.
    #[must_use = "dropping this cancels it"]
    pub fn plan_convert(
        &self,
        wanted: Option<HashSet<PathBuf>>,
    ) -> Running<Event, Option<convert::Prepared>> {
        let engine = self.clone();
        Running::start(move |report, cancel| {
            convert::prepare(engine, wanted.as_ref(), report, cancel)
        })
    }

    fn open_index(&self) -> Result<Index, Error> {
        if let Some(folder) = self.config.index.parent() {
            fs::create_dir_all(folder).map_err(|error| Error::IndexFolder {
                path: folder.to_owned(),
                error,
            })?;
        }
        Ok(Index::open(&self.config.index)?)
    }
}

/// A scan in progress.
pub type RunningScan = Running<Event, Summary>;

/// Something in progress on its own thread. Dropping it cancels it.
#[derive(Debug)]
pub struct Running<E, T> {
    events: Receiver<E>,
    cancel: Arc<AtomicBool>,
    thread: Option<JoinHandle<Result<T, Error>>>,
}

impl<E: Send + 'static, T: Send + 'static> Running<E, T> {
    /// Calls `work` with a function that reports events.
    fn start(
        work: impl FnOnce(&dyn Fn(E), &AtomicBool) -> Result<T, Error> + Send + 'static,
    ) -> Self {
        let cancel = Arc::new(AtomicBool::new(false));
        let is_cancelled = Arc::clone(&cancel);
        let (sender, events) = mpsc::channel();
        // If nobody listens, that's fine.
        let thread = thread::spawn(move || work(&|event| drop(sender.send(event)), &is_cancelled));
        Self {
            events,
            cancel,
            thread: Some(thread),
        }
    }
}

impl<E, T> Running<E, T> {
    /// What's happening. Ends when the work does.
    #[must_use]
    pub const fn events(&self) -> &Receiver<E> {
        &self.events
    }

    /// Stops soon, after the current file. Whatever is finished stays.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// Waits for the end.
    ///
    /// # Errors
    ///
    /// If the work failed.
    ///
    /// # Panics
    ///
    /// If the work did.
    pub fn finish(mut self) -> Result<T, Error> {
        let thread = self
            .thread
            .take()
            .expect("only `finish` and `drop` take it");
        thread
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    }
}

impl<E, T> Drop for Running<E, T> {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            self.cancel();
            let _ = thread.join();
        }
    }
}

/// Resolves links in the part of `path` that exists.
fn real_path(path: &Path) -> PathBuf {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    for existing in path.ancestors() {
        if let (Ok(real), Ok(rest)) = (existing.canonicalize(), path.strip_prefix(existing)) {
            // Joining an empty path would add a slash.
            return if rest.as_os_str().is_empty() {
                real
            } else {
                real.join(rest)
            };
        }
    }
    path
}
