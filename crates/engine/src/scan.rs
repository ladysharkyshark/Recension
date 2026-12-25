//! Brings the index up to date with the files.
//!
//! 1. List all folders, and compare each file's stamp with the index.
//! 2. Read the files that differ, one at a time and folder by folder. The
//!    library is on an HDD, which is slow at anything else.
//! 3. Forget the files that are gone.
//!
//! The dangerous step is the last one, because a disk that isn't mounted looks
//! just like a library whose files were all deleted.

use std::fmt;
use std::io::{self, Read, Seek};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use recension_core::file::FileKind;
use recension_core::text::{count, printable};
use recension_index::{Content, Index, Record, Stamp};

use crate::files::{Files, Item, ItemKind};
use crate::target::WORK;

/// How many files to read before saving them.
const BATCH: usize = 500;

/// How to scan.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// Read every file, even if it looks unchanged.
    pub full: bool,
}

/// Something happened during a scan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// Still listing folders, and this many files have turned up.
    Listing {
        /// Files so far.
        files: usize,
    },
    /// About to read a file.
    Reading {
        /// How many were read before this one.
        done: usize,
        /// How many there are to read.
        total: usize,
        /// This file, relative to the library.
        file: PathBuf,
    },
}

/// What a scan did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// Files in the library.
    pub files: usize,
    /// Files that weren't in the index.
    pub added: usize,
    /// Files that were in the index, but had to be read again.
    pub updated: usize,
    /// Files that are gone.
    pub removed: usize,
    /// Folders that couldn't be read, and why. The index still has whatever it
    /// knew about the files in there.
    pub unreadable_folders: Vec<(PathBuf, String)>,
    /// Links to folders. Those aren't followed.
    pub linked_folders: Vec<PathBuf>,
    /// Whether the scan was stopped early.
    pub cancelled: bool,
}

impl Summary {
    /// What the user should know, one line each.
    #[must_use]
    pub fn warnings(&self) -> Vec<String> {
        let unreadable = self.unreadable_folders.iter().map(|(folder, error)| {
            let folder = printable(&folder.to_string_lossy());
            format!("Couldn't read the folder {folder}: {error}")
        });
        let linked = self.linked_folders.iter().map(|folder| {
            let folder = printable(&folder.to_string_lossy());
            format!("Skipped the linked folder {folder}")
        });
        unreadable.chain(linked).collect()
    }
}

/// Like `120 files: 3 new, 1 changed, 0 gone`.
impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: {} new, {} changed, {} gone",
            count(self.files, "file"),
            self.added,
            self.updated,
            self.removed,
        )
    }
}

/// Why a scan didn't happen. The index is unchanged.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The library's folder is missing or can't be read.
    #[error("couldn't read the library's folder: {0}")]
    NoLibrary(io::Error),
    /// The library was full last time.
    #[error("the library is empty, but it wasn't last time. Is its disk mounted?")]
    Empty,
    /// The index can't be used.
    #[error(transparent)]
    Index(#[from] recension_index::Error),
}

/// Scans `files` into `index`.
///
/// Calls `report` for everything that happens. Stops soon after `cancel` becomes
/// true, and keeps what it has read until then.
///
/// # Errors
///
/// If the library is missing, or empty without having been empty before.
pub fn scan<F: Files>(
    files: &F,
    index: &mut Index,
    options: Options,
    report: impl FnMut(Event),
    cancel: &AtomicBool,
) -> Result<Summary, Error> {
    scan_folders(files, vec![PathBuf::new()], index, options, report, cancel)
}

/// Like [`scan`], but only looks at these folders. None may be inside of another.
pub(crate) fn scan_folders<F: Files>(
    files: &F,
    folders: Vec<PathBuf>,
    index: &mut Index,
    options: Options,
    mut report: impl FnMut(Event),
    cancel: &AtomicBool,
) -> Result<Summary, Error> {
    let is_cancelled = || cancel.load(Ordering::Relaxed);
    let mut summary = Summary::default();

    let mut known = index.stamps()?;
    known.retain(|path, _| folders.iter().any(|folder| path.starts_with(folder)));
    let is_everything = folders.iter().any(|folder| folder.as_os_str().is_empty());
    let found = list(files, folders, &mut summary, &mut report, cancel);
    let found = found.map_err(Error::NoLibrary)?;
    let Some(found) = found else {
        summary.cancelled = true;
        return Ok(summary);
    };
    summary.files = found.len();
    let is_empty = found.is_empty() && summary.unreadable_folders.is_empty();
    if is_everything && is_empty && !known.is_empty() {
        return Err(Error::Empty);
    }

    // Whatever is left in `known` afterwards is gone.
    let mut to_read = Vec::new();
    for (path, stamp) in found {
        let old = known.remove(&path);
        if options.full || old != Some(stamp) {
            to_read.push((path, stamp, old.is_some()));
        }
    }

    let total = to_read.len();
    let mut batch = Vec::new();
    for (done, (path, stamp, was_known)) in to_read.into_iter().enumerate() {
        if is_cancelled() {
            summary.cancelled = true;
            break;
        }
        report(Event::Reading {
            done,
            total,
            file: path.clone(),
        });
        batch.push(read(files, path, stamp));
        if was_known {
            summary.updated += 1;
        } else {
            summary.added += 1;
        }
        if batch.len() == BATCH {
            index.save(&batch)?;
            batch.clear();
        }
    }
    index.save(&batch)?;
    if summary.cancelled {
        return Ok(summary);
    }

    let is_uncertain = |path: &Path| {
        let folders = &summary.unreadable_folders;
        folders.iter().any(|(folder, _)| path.starts_with(folder))
    };
    let gone: Vec<_> = known
        .into_keys()
        .filter(|path| !is_uncertain(path))
        .collect();
    index.forget(gone.iter().map(PathBuf::as_path))?;
    summary.removed = gone.len();
    Ok(summary)
}

/// Finds all files in `folders`, one after the other. Returns `None` if cancelled.
///
/// This skips our unfinished files, and the trash, which some disks have in their top
/// folder. An error means that the top folder can't be read.
pub(crate) fn list<F: Files>(
    files: &F,
    mut folders: Vec<PathBuf>,
    summary: &mut Summary,
    report: &mut impl FnMut(Event),
    cancel: &AtomicBool,
) -> io::Result<Option<Vec<(PathBuf, Stamp)>>> {
    let mut found = Vec::new();
    // The next folder to list is the last one.
    folders.reverse();
    while let Some(folder) = folders.pop() {
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let mut items = match files.list(&folder) {
            Ok(items) => items,
            Err(error) if folder.as_os_str().is_empty() => return Err(error),
            Err(error) => {
                summary.unreadable_folders.push((folder, error.to_string()));
                continue;
            }
        };
        items.sort_by(|a, b| a.name.cmp(&b.name));

        let first_subfolder = folders.len();
        for Item { name, kind } in items {
            // Called `.Trash` or something like `.Trash-1000`.
            let is_trash = name.as_encoded_bytes().starts_with(b".Trash");
            if (is_trash || name == WORK) && kind == ItemKind::Folder {
                continue;
            }
            let path = folder.join(name);
            match kind {
                ItemKind::File(stamp) => found.push((path, stamp)),
                ItemKind::Folder => folders.push(path),
                ItemKind::LinkedFolder => summary.linked_folders.push(path),
            }
        }
        folders[first_subfolder..].reverse();
        report(Event::Listing { files: found.len() });
    }
    Ok(Some(found))
}

fn read<F: Files>(files: &F, path: PathBuf, stamp: Stamp) -> Record {
    match content(&path, || files.open(&path)) {
        Ok(content) => Record {
            path,
            stamp,
            content,
        },
        // This says nothing about the file, so try again next time.
        Err(error) => Record {
            path,
            stamp: Stamp::UNKNOWN,
            content: Content::Unreadable(recension_tags::Error::from(error).to_string()),
        },
    }
}

/// What the index should know about a file. Only opens it if it's music.
pub(crate) fn content<R: Read + Seek>(
    path: &Path,
    open: impl FnOnce() -> io::Result<R>,
) -> io::Result<Content> {
    if FileKind::of(path) != FileKind::Audio {
        return Ok(Content::Other);
    }
    match recension_tags::read(open()?) {
        Ok(contents) => Ok(Content::Audio(contents.audio, contents.tags)),
        Err(recension_tags::Error::Io(error)) => Err(error),
        Err(error) => Ok(Content::Unreadable(error.to_string())),
    }
}
