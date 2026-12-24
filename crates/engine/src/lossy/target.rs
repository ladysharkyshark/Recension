//! Changes files in the copy.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use recension_index::Stamp;

use crate::files::stamp;
use crate::trash::{rename_new, trash};

/// Unfinished files go into this folder in the copy.
pub(crate) const WORK: &str = ".recension-unfinished";

/// The folder with the copy. Tests use one that can fail.
///
/// All paths are relative to that folder.
pub trait Target {
    /// The current state of a file, or `None` if there is none.
    ///
    /// # Errors
    ///
    /// If that can't be told.
    fn stamp(&self, file: &Path) -> io::Result<Option<Stamp>>;

    /// Creates a file and waits until it's safely on the disk.
    ///
    /// # Errors
    ///
    /// If it exists or can't be written.
    fn create(&self, file: &Path, content: &mut Content<'_>) -> io::Result<Stamp>;

    /// Whether a file has exactly this content.
    ///
    /// # Errors
    ///
    /// If one of them can't be read.
    fn is_same(&self, file: &Path, content: &mut dyn Read) -> io::Result<bool>;

    /// Moves a file within the copy, and creates the folder for it.
    ///
    /// # Errors
    ///
    /// If that's not possible, or if there's a file at `to`, but `replace` is
    /// false.
    fn rename(&self, from: &Path, to: &Path, replace: bool) -> io::Result<()>;

    /// Moves a file to the trash.
    ///
    /// # Errors
    ///
    /// If that's not possible. Then the file is still there.
    fn trash(&self, file: &Path) -> io::Result<()>;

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

    fn trash(&self, file: &Path) -> io::Result<()> {
        trash(&self.root.join(file), self.home.as_deref())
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
