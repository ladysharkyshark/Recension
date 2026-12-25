//! Moves files to the desktop's trash.
//!
//! This follows the [specification][spec], so files can be restored from any file
//! manager. It only ever renames files. If a disk has no usable trash, the file
//! stays where it is.
//!
//! [spec]: https://specifications.freedesktop.org/trash-spec/latest/

use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};

use jiff::ZonedDateTime;
use rustix::fs::{CWD, RenameFlags, renameat_with};

/// Names may have 255 bytes on most file systems. This leaves space for a number
/// and `.trashinfo`.
const NAME: usize = 230;

/// A file in the trash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trashed {
    /// Where it was.
    original: PathBuf,
    /// Where it is.
    file: PathBuf,
    /// The description next to it.
    info: PathBuf,
}

/// Moves `file` to the trash on its own disk.
///
/// `home` is the user's data folder, usually `~/.local/share`.
pub(crate) fn trash(file: &Path, home: Option<&Path>) -> io::Result<Trashed> {
    let name = file.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    // Only the folder may be a link. If the file is one, the link itself goes.
    let folder = file.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let file = folder.canonicalize()?.join(name);
    let device = file.symlink_metadata()?.dev();

    let (trash, original) = match home {
        Some(home) if device_of(home)? == device => (home.join("Trash"), file.as_path()),
        _ => {
            let top = top_folder(&file, device)?;
            // The path in here is relative, in case the disk gets mounted elsewhere.
            let original = file.strip_prefix(top).map_err(io::Error::other)?;
            (shared_trash(top), original)
        }
    };
    for folder in ["files", "info"] {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(trash.join(folder))?;
    }
    if trash.metadata()?.dev() != device {
        return Err(io::ErrorKind::CrossesDevices.into());
    }
    let info = format!(
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        encode(original),
        ZonedDateTime::now().strftime("%Y-%m-%dT%H:%M:%S"),
    );
    move_into(&trash, &file, name, info.as_bytes())
}

/// The device of the first folder that exists.
fn device_of(folder: &Path) -> io::Result<u64> {
    for folder in folder.ancestors() {
        match folder.metadata() {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            metadata => return Ok(metadata?.dev()),
        }
    }
    Err(io::ErrorKind::NotFound.into())
}

/// Where the disk with `file` is mounted.
fn top_folder(file: &Path, device: u64) -> io::Result<&Path> {
    let mut top = file.parent().ok_or(io::ErrorKind::InvalidInput)?;
    while let Some(parent) = top.parent()
        && parent.metadata()?.dev() == device
    {
        top = parent;
    }
    Ok(top)
}

fn shared_trash(top: &Path) -> PathBuf {
    let user = rustix::process::getuid().as_raw();
    let shared = top.join(".Trash");
    // An administrator can set this one up. It's only safe if users can't delete
    // each other's files.
    match shared.symlink_metadata() {
        Ok(metadata) if metadata.is_dir() && metadata.mode() & 0o1000 != 0 => {
            shared.join(user.to_string())
        }
        _ => top.join(format!(".Trash-{user}")),
    }
}

fn move_into(trash: &Path, file: &Path, name: &OsStr, info: &[u8]) -> io::Result<Trashed> {
    let name = OsStr::from_bytes(&name.as_bytes()[..name.len().min(NAME)]);
    for number in 1..10_000 {
        let mut name = name.to_owned();
        if number > 1 {
            name.push(format!(" {number}"));
        }
        // Creating this file reserves the name.
        let mut info_name: OsString = name.clone();
        info_name.push(".trashinfo");
        let info_path = trash.join("info").join(info_name);
        let mut info_file = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&info_path)
        {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            file => file?,
        };
        let trashed = trash.join("files").join(name);
        let result = info_file
            .write_all(info)
            .and_then(|()| rename_new(file, &trashed));
        if let Err(error) = result {
            // We made it just now, and it describes a file that isn't there.
            fs::remove_file(&info_path)?;
            if error.kind() == io::ErrorKind::AlreadyExists {
                continue;
            }
            return Err(error);
        }
        return Ok(Trashed {
            original: file.to_owned(),
            file: trashed,
            info: info_path,
        });
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// Moves a file back to where it was, unless there's another one now.
pub(crate) fn restore(trashed: &Trashed) -> io::Result<()> {
    if let Some(folder) = trashed.original.parent() {
        fs::create_dir_all(folder)?;
    }
    rename_new(&trashed.file, &trashed.original)?;
    // Without the file, this describes nothing. It's fine if it stays.
    let _ = fs::remove_file(&trashed.info);
    Ok(())
}

/// Renames a file, unless there's already something at `to`.
pub(crate) fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    Ok(renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE)?)
}

/// Writes a path like in a URL.
fn encode(path: &Path) -> String {
    let mut encoded = String::new();
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-_.~".contains(&byte) {
            encoded.push(byte.into());
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn setup() -> (TempDir, PathBuf, PathBuf) {
        let folder = TempDir::new().unwrap();
        let home = folder.path().join("home");
        let file = folder.path().join("täst 1%.mp3");
        fs::write(&file, "one").unwrap();
        (folder, home, file)
    }

    #[test]
    fn keeps_the_file_and_where_it_was() {
        let (_folder, home, file) = setup();
        trash(&file, Some(&home)).unwrap();
        assert!(!file.exists());
        let trashed = home.join("Trash/files/täst 1%.mp3");
        assert_eq!(fs::read_to_string(trashed).unwrap(), "one");
        let info = home.join("Trash/info/täst 1%.mp3.trashinfo");
        let info = fs::read_to_string(info).unwrap();
        let lines: Vec<_> = info.lines().collect();
        assert_eq!(lines[0], "[Trash Info]");
        assert!(lines[1].starts_with("Path=/"), "{info}");
        assert!(lines[1].ends_with("/t%C3%A4st%201%25.mp3"), "{info}");
        assert_eq!(lines[2].len(), "DeletionDate=2026-12-24T12:00:00".len());
    }

    #[test]
    fn never_replaces_anything_in_the_trash() {
        let (_folder, home, file) = setup();
        for content in ["one", "two", "three"] {
            fs::write(&file, content).unwrap();
            trash(&file, Some(&home)).unwrap();
        }
        let files = home.join("Trash/files");
        assert_eq!(
            fs::read_to_string(files.join("täst 1%.mp3")).unwrap(),
            "one"
        );
        assert_eq!(
            fs::read_to_string(files.join("täst 1%.mp3 2")).unwrap(),
            "two"
        );
        assert_eq!(
            fs::read_to_string(files.join("täst 1%.mp3 3")).unwrap(),
            "three"
        );

        // Someone else left a file there without a description.
        fs::write(files.join("täst 1%.mp3 4"), "four").unwrap();
        fs::write(&file, "five").unwrap();
        trash(&file, Some(&home)).unwrap();
        assert_eq!(
            fs::read_to_string(files.join("täst 1%.mp3 4")).unwrap(),
            "four"
        );
        assert_eq!(
            fs::read_to_string(files.join("täst 1%.mp3 5")).unwrap(),
            "five"
        );
        assert_eq!(fs::read_dir(home.join("Trash/info")).unwrap().count(), 4);
    }

    #[test]
    fn gives_files_back() {
        let (_folder, home, file) = setup();
        let trashed = trash(&file, Some(&home)).unwrap();
        fs::write(&file, "two").unwrap();
        assert!(restore(&trashed).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "two");
        fs::remove_file(&file).unwrap();
        restore(&trashed).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "one");
        assert_eq!(fs::read_dir(home.join("Trash/files")).unwrap().count(), 0);
        assert_eq!(fs::read_dir(home.join("Trash/info")).unwrap().count(), 0);
    }

    #[test]
    fn copes_with_long_names() {
        let (folder, home, _) = setup();
        let file = folder.path().join("x".repeat(255));
        for _ in 0..2 {
            fs::write(&file, "").unwrap();
            trash(&file, Some(&home)).unwrap();
        }
        assert_eq!(fs::read_dir(home.join("Trash/files")).unwrap().count(), 2);
    }

    #[test]
    fn leaves_the_file_if_there_is_no_trash() {
        let (_folder, home, file) = setup();
        fs::create_dir(&home).unwrap();
        fs::write(home.join("Trash"), "in the way").unwrap();
        assert!(trash(&file, Some(&home)).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "one");
    }
}
