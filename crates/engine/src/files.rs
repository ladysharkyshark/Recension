//! Looks at files, without any way to change them.

use std::ffi::OsString;
use std::fs::{self, File, Metadata};
use std::io::{self, Read, Seek};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use recension_index::Stamp;

/// A folder full of files. Tests use a fake one.
///
/// All paths are relative to that folder, and it has the empty path itself.
/// There are no functions for writing on purpose.
pub trait Files {
    /// An open file.
    type File: Read + Seek;

    /// What is directly inside of a folder, in any order.
    ///
    /// # Errors
    ///
    /// If the folder can't be read completely.
    fn list(&self, folder: &Path) -> io::Result<Vec<Item>>;

    /// Opens a file for reading.
    ///
    /// # Errors
    ///
    /// If that's not possible.
    fn open(&self, file: &Path) -> io::Result<Self::File>;
}

/// Something in a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// Its name, without the folder.
    pub name: OsString,
    /// What it is.
    pub kind: ItemKind,
}

/// What something in a folder is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemKind {
    /// A file, or a link to one.
    File(Stamp),
    /// A folder.
    Folder,
    /// A link to a folder. It could lead back to where we came from.
    LinkedFolder,
}

/// A real folder.
#[derive(Clone, Debug)]
pub struct Disk {
    root: PathBuf,
}

impl Disk {
    /// Looks at the files in `root`.
    #[must_use]
    pub const fn new(root: PathBuf) -> Self {
        Self { root }
    }
}

impl Files for Disk {
    type File = File;

    fn list(&self, folder: &Path) -> io::Result<Vec<Item>> {
        let mut items = Vec::new();
        for entry in fs::read_dir(self.root.join(folder))? {
            let entry = entry?;
            let kind = match kind(&entry) {
                Ok(Some(kind)) => kind,
                Ok(None) => continue,
                // Deleted just now, or a link to nowhere.
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            items.push(Item {
                name: entry.file_name(),
                kind,
            });
        }
        Ok(items)
    }

    fn open(&self, file: &Path) -> io::Result<File> {
        File::open(self.root.join(file))
    }
}

/// `None` for things like sockets.
fn kind(entry: &fs::DirEntry) -> io::Result<Option<ItemKind>> {
    let mut metadata = entry.metadata()?;
    let is_link = metadata.is_symlink();
    if is_link {
        metadata = fs::metadata(entry.path())?;
    }
    Ok(if metadata.is_file() {
        Some(ItemKind::File(stamp(&metadata)))
    } else if metadata.is_dir() {
        Some(if is_link {
            ItemKind::LinkedFolder
        } else {
            ItemKind::Folder
        })
    } else {
        None
    })
}

pub(crate) fn stamp(metadata: &Metadata) -> Stamp {
    let time =
        |seconds: i64, nanos: i64| seconds.saturating_mul(1_000_000_000).saturating_add(nanos);
    Stamp {
        size: metadata.size(),
        modified: time(metadata.mtime(), metadata.mtime_nsec()),
        changed: time(metadata.ctime(), metadata.ctime_nsec()),
    }
}
