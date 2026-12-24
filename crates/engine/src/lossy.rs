//! Keeps the lossy copy up to date.
//!
//! [`Engine::plan_lossy`](crate::Engine::plan_lossy) scans the library and shows
//! what has to change. Nothing happens to the copy until someone calls
//! [`Prepared::run`].

use std::collections::HashMap;
use std::fmt;
use std::fs::{File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::thread;

use recension_core::lossy::{self, Plan, Settings, Situation};
use recension_core::text::count;
use recension_index::Stamp;

use crate::config::{Config, Folders};
use crate::files::{Disk, Files};
use crate::scan::{self, Options};
use crate::{Engine, Running, real_path};

pub mod encode;
pub mod run;
pub mod target;

use encode::Encoders;
use run::Run;
use target::Folder;

/// Why there's no plan. The copy is unchanged.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The settings don't say where the copy should go.
    #[error("there's no folder for the lossy copy yet. Set one with `recension config lossy-copy`")]
    NoSetting,
    /// The folder for the copy is missing or can't be read.
    ///
    /// It isn't created automatically, because it may be on a disk that just isn't
    /// mounted.
    #[error("couldn't open the folder for the lossy copy, {}: {error}", folder.display())]
    NoFolder {
        /// The folder.
        folder: PathBuf,
        /// What the system said.
        error: io::Error,
    },
    /// The copy contains another important folder or file, or the other way round.
    #[error("the lossy copy can't share a folder with {}", .0.display())]
    Overlap(PathBuf),
    /// Another run is in progress.
    #[error("the lossy copy is already being updated")]
    Busy,
    /// Part of the copy can't be read, so we don't know what's there.
    #[error("couldn't read {} in the lossy copy: {error}", folder.display())]
    Unreadable {
        /// A folder in the copy.
        folder: PathBuf,
        /// What the system said.
        error: String,
    },
    /// The library is empty.
    #[error(transparent)]
    Plan(#[from] lossy::Error),
}

/// A reason to ask once more before running a plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doubt {
    /// So many files would disappear that the folder may be the wrong one.
    RemovesALot {
        /// How many would be deleted or go to the trash.
        removals: usize,
        /// How many there are.
        files: usize,
    },
    /// The copy is empty, but it wasn't last time. Its disk may not be mounted.
    CopyIsGone,
}

impl fmt::Display for Doubt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::RemovesALot { removals, files } => write!(
                f,
                "This removes {removals} of the {} in the lossy copy.",
                count(files, "file")
            ),
            Self::CopyIsGone => f.write_str(
                "The lossy copy is empty, but it wasn't last time. Is its disk mounted?",
            ),
        }
    }
}

/// A plan that's ready to run.
///
/// Until this is dropped, no one else can update the copy.
#[derive(Debug)]
pub struct Prepared {
    engine: Engine,
    folder: PathBuf,
    settings: Settings,
    plan: Plan,
    scan: scan::Summary,
    is_gone: bool,
    copy: HashMap<PathBuf, Stamp>,
    /// Open and locked.
    lock: File,
}

impl Prepared {
    /// What would happen.
    #[must_use]
    pub const fn plan(&self) -> &Plan {
        &self.plan
    }

    /// What the scan of the library has found.
    #[must_use]
    pub const fn scan(&self) -> &scan::Summary {
        &self.scan
    }

    /// Reasons to ask once more. Usually there are none.
    #[must_use]
    pub fn doubts(&self) -> Vec<Doubt> {
        let removes_a_lot = self.plan.removes_a_lot().then(|| Doubt::RemovesALot {
            removals: self.plan.removals(),
            files: self.plan.files_in_copy,
        });
        let is_gone = self.is_gone.then_some(Doubt::CopyIsGone);
        removes_a_lot.into_iter().chain(is_gone).collect()
    }

    /// Does what the plan says, on its own threads.
    #[must_use = "dropping this cancels the run"]
    pub fn run(self) -> Running<run::Event, run::Summary> {
        Running::start(move |report, cancel| {
            let mut index = self.engine.open_index()?;
            let library = self.engine.library()?;
            let tags = library
                .tracks()
                .iter()
                .map(|track| (track.track.path.as_path(), &track.track.tags))
                .collect();
            let run = Run {
                library: &Disk::new(self.engine.config.library.clone()),
                target: &target(&self.folder),
                encoder: &Encoders,
                copy: &self.copy,
                tags: &tags,
                settings: self.settings,
                threads: thread::available_parallelism().map_or(1, Into::into),
            };
            let summary = run.run(self.plan, &mut index, report, cancel)?;
            drop(self.lock);
            Ok(summary)
        })
    }
}

/// See [`Engine::plan_lossy`](crate::Engine::plan_lossy). Returns `None` if
/// cancelled.
pub(crate) fn prepare(
    engine: Engine,
    mut report: impl FnMut(scan::Event),
    cancel: &AtomicBool,
) -> Result<Option<Prepared>, crate::Error> {
    let folder = engine.config.lossy_copy.clone().ok_or(Error::NoSetting)?;
    // Some folder may have been replaced with a link since the engine was created.
    check_folder(&engine.config, &folder)?;
    let settings = Settings {
        bitrate: engine.config.lossy_bitrate,
    };
    let lock = lock(&folder)?;

    let library = Disk::new(engine.config.library.clone());
    let mut index = engine.open_index()?;
    let scan = scan::scan(
        &library,
        &mut index,
        Options::default(),
        &mut report,
        cancel,
    )?;
    if scan.cancelled {
        return Ok(None);
    }

    run::recover(&mut index, &target(&folder))?;
    let Some(copy) = list(&Disk::new(folder.clone()), &folder, &mut report, cancel)? else {
        return Ok(None);
    };
    let made = index.made()?;
    let unreadable_folders: Vec<_> = scan
        .unreadable_folders
        .iter()
        .map(|(folder, _)| folder.clone())
        .collect();
    let plan = lossy::plan(&Situation {
        library: &engine.library()?,
        files: &index.stamps()?,
        unreadable_folders: &unreadable_folders,
        copy: &copy,
        made: &made,
        settings,
    })
    .map_err(Error::from)?;
    Ok(Some(Prepared {
        engine,
        folder,
        settings,
        plan,
        scan,
        is_gone: copy.is_empty() && !made.is_empty(),
        copy,
        lock,
    }))
}

/// Makes sure that the copy can't get mixed up with anything else.
pub(crate) fn check_folder(config: &Config, folder: &Path) -> Result<(), Error> {
    let folder = real_path(folder);
    for path in [&config.library, &config.index, &config.covers] {
        let path = real_path(path);
        if path.starts_with(&folder) || folder.starts_with(&path) {
            return Err(Error::Overlap(path));
        }
    }
    Ok(())
}

fn target(folder: &Path) -> Folder {
    let home = Folders::from_env()
        .ok()
        .map(|folders| folders.data().to_owned());
    Folder::new(folder.to_owned(), home)
}

/// Makes sure that nobody else works on this folder. The system releases the lock
/// when the file is closed, even if we crash.
fn lock(folder: &Path) -> Result<File, Error> {
    let failed = |error| Error::NoFolder {
        folder: folder.to_owned(),
        error,
    };
    if !folder.metadata().map_err(failed)?.is_dir() {
        return Err(failed(io::ErrorKind::NotADirectory.into()));
    }
    let file = File::open(folder).map_err(failed)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(Error::Busy),
        Err(TryLockError::Error(error)) => Err(failed(error)),
    }
}

/// All files in the copy.
fn list(
    files: &impl Files,
    folder: &Path,
    report: &mut impl FnMut(scan::Event),
    cancel: &AtomicBool,
) -> Result<Option<HashMap<PathBuf, Stamp>>, Error> {
    let mut summary = scan::Summary::default();
    let found =
        scan::list(files, &mut summary, report, cancel).map_err(|error| Error::NoFolder {
            folder: folder.to_owned(),
            error,
        })?;
    if let Some((folder, error)) = summary.unreadable_folders.pop() {
        return Err(Error::Unreadable { folder, error });
    }
    Ok(found.map(|found| found.into_iter().collect()))
}
