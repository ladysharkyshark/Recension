//! Changes files, in the lossy copy and in the library.

use std::collections::BTreeSet;
use std::fs::{self, File, TryLockError};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use recension_index::Stamp;
use rustix::fs::{Advice, fadvise};

use crate::files::stamp;
pub use crate::trash::Trashed;
use crate::trash::{rename_new, restore, trash};

/// Unfinished files go into this folder inside of the other one.
pub(crate) const WORK: &str = ".recension-unfinished";

/// A folder whose files we may change. Tests use one that can fail.
///
/// All paths are relative to that folder.
pub trait Target {
    /// The current state of a file, or `None` if there is none.
    ///
    /// # Errors
    ///
    /// If that can't be told.
    fn stamp(&self, file: &Path) -> io::Result<Option<Stamp>>;

    /// Opens a file for reading.
    ///
    /// # Errors
    ///
    /// If that's not possible.
    fn open(&self, file: &Path) -> io::Result<File>;

    /// Creates a file and waits until it's safely on the disk.
    ///
    /// # Errors
    ///
    /// If it exists or can't be written.
    fn create(&self, file: &Path, content: &mut Content<'_>) -> io::Result<Stamp>;

    /// Whether a file has exactly this content. As far as the system allows, this
    /// reads what's really on the disk, and not a copy in memory.
    ///
    /// # Errors
    ///
    /// If one of them can't be read.
    fn is_same(&self, file: &Path, content: &mut dyn Read) -> io::Result<bool>;

    /// Moves a file within the folder, and creates the folder for it.
    ///
    /// # Errors
    ///
    /// If that's not possible, or if there's a file at `to`, but `replace` is
    /// false.
    fn rename(&self, from: &Path, to: &Path, replace: bool) -> io::Result<()>;

    /// Gives a file a second name, and creates the folder for it.
    ///
    /// # Errors
    ///
    /// If that's not possible, or if there's a file at `to`.
    fn link(&self, from: &Path, to: &Path) -> io::Result<()>;

    /// Lets the same people use `to` as `from`.
    ///
    /// # Errors
    ///
    /// If that's not possible.
    fn copy_permissions(&self, from: &Path, to: &Path) -> io::Result<()>;

    /// Moves a file to the trash.
    ///
    /// # Errors
    ///
    /// If that's not possible. Then the file is still there.
    fn trash(&self, file: &Path) -> io::Result<Trashed>;

    /// Moves a file from the trash back to where it was.
    ///
    /// # Errors
    ///
    /// If that's not possible, or if there's another file now.
    fn restore(&self, file: &Trashed) -> io::Result<()>;

    /// Deletes a file for good.
    ///
    /// # Errors
    ///
    /// If that's not possible.
    fn delete(&self, file: &Path) -> io::Result<()>;

    /// Deletes a folder if it's empty.
    ///
    /// # Errors
    ///
    /// If it isn't, or can't be deleted.
    fn delete_folder(&self, folder: &Path) -> io::Result<()>;

    /// Waits until all changes to the names in this folder are on the disk.
    ///
    /// # Errors
    ///
    /// If that can't be guaranteed.
    fn sync(&self, folder: &Path) -> io::Result<()>;

    /// Deletes all unfinished files.
    ///
    /// # Errors
    ///
    /// If that's not possible.
    fn clean_up(&self) -> io::Result<()>;
}

/// What to write into a file.
#[derive(Debug)]
pub enum Content<'a> {
    /// These bytes.
    Bytes(&'a [u8]),
    /// Whatever is in this file. If the file system can, it shares the space.
    File(&'a mut File),
}

/// A real folder.
#[derive(Clone, Debug)]
pub struct Folder {
    root: PathBuf,
    /// The user's data folder, where the trash is.
    home: Option<PathBuf>,
}

impl Folder {
    /// Works in `root`. The user's own trash is in `home`, which is usually
    /// `~/.local/share`.
    #[must_use]
    pub const fn new(root: PathBuf, home: Option<PathBuf>) -> Self {
        Self { root, home }
    }
}

impl Target for Folder {
    fn stamp(&self, file: &Path) -> io::Result<Option<Stamp>> {
        match fs::metadata(self.root.join(file)) {
            Ok(metadata) if metadata.is_file() => Ok(Some(stamp(&metadata))),
            Ok(_) => Err(io::Error::other("this isn't a file")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn open(&self, file: &Path) -> io::Result<File> {
        File::open(self.root.join(file))
    }

    fn create(&self, file: &Path, content: &mut Content<'_>) -> io::Result<Stamp> {
        let path = self.root.join(file);
        fs::create_dir_all(path.parent().unwrap_or(&self.root))?;
        let mut file = File::create_new(path)?;
        match content {
            Content::Bytes(bytes) => io::copy(bytes, &mut file)?,
            Content::File(source) => io::copy(source, &mut file)?,
        };
        file.sync_all()?;
        Ok(stamp(&file.metadata()?))
    }

    fn is_same(&self, file: &Path, content: &mut dyn Read) -> io::Result<bool> {
        const CHUNK: usize = 1 << 20;
        let mut file = File::open(self.root.join(file))?;
        // This is only a wish, and some file systems ignore it.
        let _ = fadvise(&file, 0, None, Advice::DontNeed);
        let (mut a, mut b) = (Vec::new(), Vec::new());
        loop {
            a.clear();
            b.clear();
            file.by_ref().take(CHUNK as u64).read_to_end(&mut a)?;
            content.take(CHUNK as u64).read_to_end(&mut b)?;
            if a != b {
                return Ok(false);
            }
            if a.is_empty() {
                return Ok(true);
            }
        }
    }

    fn rename(&self, from: &Path, to: &Path, replace: bool) -> io::Result<()> {
        let (from, to) = (self.root.join(from), self.root.join(to));
        fs::create_dir_all(to.parent().unwrap_or(&self.root))?;
        if replace {
            fs::rename(from, to)
        } else {
            rename_new(&from, &to)
        }
    }

    fn link(&self, from: &Path, to: &Path) -> io::Result<()> {
        let to = self.root.join(to);
        fs::create_dir_all(to.parent().unwrap_or(&self.root))?;
        fs::hard_link(self.root.join(from), to)
    }

    fn copy_permissions(&self, from: &Path, to: &Path) -> io::Result<()> {
        let permissions = fs::metadata(self.root.join(from))?.permissions();
        fs::set_permissions(self.root.join(to), permissions)
    }

    fn trash(&self, file: &Path) -> io::Result<Trashed> {
        trash(&self.root.join(file), self.home.as_deref())
    }

    fn restore(&self, file: &Trashed) -> io::Result<()> {
        restore(file)
    }

    fn delete(&self, file: &Path) -> io::Result<()> {
        fs::remove_file(self.root.join(file))
    }

    fn delete_folder(&self, folder: &Path) -> io::Result<()> {
        fs::remove_dir(self.root.join(folder))
    }

    fn sync(&self, folder: &Path) -> io::Result<()> {
        File::open(self.root.join(folder))?.sync_all()
    }

    fn clean_up(&self) -> io::Result<()> {
        match fs::remove_dir_all(self.root.join(WORK)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

/// Adds all folders around `file`.
pub(crate) fn add_folders(folders: &mut BTreeSet<PathBuf>, file: &Path) {
    folders.extend(file.ancestors().skip(1).map(Path::to_owned));
}

/// Waits until all changes to the names in these folders are on the disk.
pub(crate) fn sync(target: &impl Target, folders: &BTreeSet<PathBuf>) -> io::Result<()> {
    for folder in folders {
        match target.sync(folder) {
            // It couldn't even be created, or it's gone again.
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            result => result?,
        }
    }
    Ok(())
}

/// Deletes the folders around files that are gone, if nothing else is there.
pub(crate) fn delete_empty_folders<'a>(
    target: &impl Target,
    gone: impl IntoIterator<Item = &'a PathBuf>,
) {
    let mut folders = BTreeSet::new();
    for file in gone {
        add_folders(&mut folders, file);
    }
    // The innermost ones come last. The first is the target itself.
    for folder in folders.iter().skip(1).rev() {
        // Most aren't empty, and an empty one does no harm.
        let _ = target.delete_folder(folder);
    }
}

/// Makes sure that nobody else works on this folder. The system releases the lock when
/// the file is closed, even if we crash. Returns `None` if somebody does.
pub(crate) fn lock(folder: &Path) -> io::Result<Option<File>> {
    if !folder.metadata()?.is_dir() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    let file = File::open(folder)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error),
    }
}
