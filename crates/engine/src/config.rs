//! The settings, and where things are.

use std::env;
use std::ffi::OsString;
use std::fs::{self, File, Permissions};
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use toml_edit::DocumentMut;

use crate::Engine;

/// The settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// The folder with the music.
    pub library: PathBuf,
    /// The index file.
    pub index: PathBuf,
    /// A folder for small versions of covers. It can be deleted at any time.
    pub covers: PathBuf,
    /// A file for the page that was open last.
    pub last_page: PathBuf,
    /// What the window starts with.
    pub first_page: FirstPage,
    /// The window's colours.
    pub theme: Theme,
}

/// What the window starts with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FirstPage {
    /// All albums.
    #[default]
    Albums,
    /// All artists.
    Artists,
    /// All tracks.
    Tracks,
    /// Whatever has the most to fix.
    ToFix,
    /// The one that was open last.
    Last,
}

/// The window's colours.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Theme {
    /// Like the rest of the desktop.
    #[default]
    System,
    /// Always light.
    Light,
    /// Always dark.
    Dark,
}

impl FirstPage {
    /// Every choice, in the order to show them.
    pub const ALL: [Self; 5] = [
        Self::Albums,
        Self::Artists,
        Self::Tracks,
        Self::ToFix,
        Self::Last,
    ];

    /// The word for it in the settings file.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Albums => "albums",
            Self::Artists => "artists",
            Self::Tracks => "tracks",
            Self::ToFix => "to-fix",
            Self::Last => "last",
        }
    }
}

impl Theme {
    /// Every choice, in the order to show them.
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    /// The word for it in the settings file.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
}

/// A new value for one setting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// See [`Config::library`]. It can start with `~`.
    Library(PathBuf),
    /// See [`Config::first_page`].
    FirstPage(FirstPage),
    /// See [`Config::theme`].
    Theme(Theme),
}

/// Why there are no usable settings.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The file doesn't say where the music is, or doesn't exist.
    #[error(
        "there's no music folder yet. Set one with `recension config library`, or with\n\
         a line like this in {}:\n\
         library = \"/path/to/your/music\"",
        .0.display()
    )]
    NoLibrary(PathBuf),
    /// The file couldn't be read.
    #[error("couldn't read {}: {error}", path.display())]
    Unreadable {
        /// The file.
        path: PathBuf,
        /// What the system said.
        error: io::Error,
    },
    /// The file has a mistake in it.
    #[error("there's a mistake in {}:\n{error}", path.display())]
    Invalid {
        /// The file.
        path: PathBuf,
        /// What and where.
        error: String,
    },
    /// The file couldn't be changed. It's still as it was.
    #[error("couldn't save {}: {error}", path.display())]
    Unwritable {
        /// The file.
        path: PathBuf,
        /// What the system said.
        error: io::Error,
    },
    /// The library isn't a full path.
    #[error("the library has to be a full path, but it's {}", .0.display())]
    RelativeLibrary(PathBuf),
    /// The new library isn't there.
    #[error("there's no folder at {}", .0.display())]
    NotAFolder(PathBuf),
    /// TOML can only hold valid text.
    #[error("the settings can't hold the name of this folder: {}", .0.display())]
    UnusualName(PathBuf),
    /// There's no home folder to look in.
    #[error("couldn't find your home folder, because HOME isn't set")]
    NoHome,
}

/// The settings file.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Values {
    library: Option<PathBuf>,
    #[serde(default)]
    first_page: FirstPage,
    #[serde(default)]
    theme: Theme,
}

/// The user's folders, following the [XDG specification][xdg].
///
/// [xdg]: https://specifications.freedesktop.org/basedir-spec/latest/
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folders {
    home: PathBuf,
    config: PathBuf,
    data: PathBuf,
    state: PathBuf,
    cache: PathBuf,
}

impl Folders {
    /// Finds them with the environment variables of this process.
    ///
    /// # Errors
    ///
    /// If `HOME` isn't set.
    pub fn from_env() -> Result<Self, Error> {
        Self::from_vars(|name| env::var_os(name))
    }

    /// Finds them with other variables, for tests.
    ///
    /// # Errors
    ///
    /// If there's no `HOME`.
    pub fn from_vars(var: impl Fn(&str) -> Option<OsString>) -> Result<Self, Error> {
        // The specification says to ignore relative paths.
        let folder = |name| var(name).map(PathBuf::from).filter(|p| p.is_absolute());
        let home = folder("HOME").ok_or(Error::NoHome)?;
        Ok(Self {
            config: folder("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config")),
            data: folder("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share")),
            state: folder("XDG_STATE_HOME").unwrap_or_else(|| home.join(".local/state")),
            cache: folder("XDG_CACHE_HOME").unwrap_or_else(|| home.join(".cache")),
            home,
        })
    }

    /// Where programs keep the user's files, usually `~/.local/share`. The trash is
    /// in there.
    #[must_use]
    pub fn data(&self) -> &Path {
        &self.data
    }

    /// Where the settings are, unless the user says otherwise.
    #[must_use]
    pub fn config_file(&self) -> PathBuf {
        self.config.join("recension/config.toml")
    }
}

impl Config {
    /// Reads the settings from `file`.
    ///
    /// # Errors
    ///
    /// If the file is missing or has mistakes in it.
    pub fn load(file: &Path, folders: &Folders) -> Result<Self, Error> {
        Self::parse(&read(file)?, file, folders)
    }

    /// Changes one setting in `file`, and returns all of them.
    ///
    /// This reads the file again, so changes from elsewhere aren't lost. The
    /// rest of the file stays the same, including comments. If anything goes
    /// wrong, all of it does.
    ///
    /// # Errors
    ///
    /// If the file can't be written, or if the settings would be unusable.
    pub fn change(file: &Path, folders: &Folders, change: &Change) -> Result<Self, crate::Error> {
        let mut settings: DocumentMut =
            read(file)?.parse().map_err(|error| invalid(file, error))?;
        let (name, value) = match change {
            Change::Library(library) => {
                let text = library.to_str();
                let text = text.ok_or_else(|| Error::UnusualName(library.clone()))?;
                ("library", text)
            }
            Change::FirstPage(page) => ("first-page", page.name()),
            Change::Theme(theme) => ("theme", theme.name()),
        };
        let mut value = toml_edit::Value::from(value);
        if let Some(old) = settings.get(name).and_then(|item| item.as_value()) {
            // This is where a comment at the end of the line is.
            *value.decor_mut() = old.decor().clone();
        }
        // `insert` would drop the comments above it.
        settings[name] = toml_edit::Item::Value(value);

        let text = settings.to_string();
        let config = Self::parse(&text, file, folders)?;
        Engine::new(config.clone())?;
        if matches!(change, Change::Library(_)) && !config.library.is_dir() {
            return Err(Error::NotAFolder(config.library).into());
        }
        replace(file, |new| new.write_all(text.as_bytes())).map_err(|error| Error::Unwritable {
            path: file.to_owned(),
            error,
        })?;
        Ok(config)
    }

    fn parse(text: &str, file: &Path, folders: &Folders) -> Result<Self, Error> {
        let values: Values = toml::from_str(text).map_err(|error| invalid(file, error))?;
        let library = values
            .library
            .ok_or_else(|| Error::NoLibrary(file.to_owned()))?;
        let library = match library.strip_prefix("~") {
            Ok(rest) => folders.home.join(rest),
            Err(_) => library,
        };
        if !library.is_absolute() {
            return Err(Error::RelativeLibrary(library));
        }
        Ok(Self {
            library,
            index: folders.data.join("recension/index.db"),
            covers: folders.cache.join("recension/covers"),
            last_page: folders.state.join("recension/last-page"),
            first_page: values.first_page,
            theme: values.theme,
        })
    }
}

/// The content of `file`. Not having one is like having an empty one.
fn read(file: &Path) -> Result<String, Error> {
    match fs::read_to_string(file) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        result => result.map_err(|error| Error::Unreadable {
            path: file.to_owned(),
            error,
        }),
    }
}

fn invalid(file: &Path, error: impl ToString) -> Error {
    Error::Invalid {
        path: file.to_owned(),
        error: error.to_string(),
    }
}

/// Gives `file` new content, or leaves it as it was if `write` fails.
fn replace(file: &Path, write: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<()> {
    // If it's a link into someone's dotfiles, the link should stay.
    let target = match file.canonicalize() {
        Err(error) if error.kind() == io::ErrorKind::NotFound && !file.is_symlink() => {
            file.to_owned()
        }
        result => result?,
    };
    let folder = target.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(folder)?;

    let mut new = tempfile::Builder::new()
        .prefix(".recension-")
        // Less whatever the user doesn't want new files to have.
        .permissions(Permissions::from_mode(0o666))
        .tempfile_in(folder)?;
    write(new.as_file_mut())?;
    match target.metadata() {
        Ok(old) => new.as_file().set_permissions(old.permissions())?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    new.as_file().sync_all()?;
    new.persist(&target)?;
    File::open(folder)?.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folders(vars: &[(&str, &str)]) -> Result<Folders, Error> {
        Folders::from_vars(|name| {
            let (_, value) = vars.iter().find(|(known, _)| *known == name)?;
            Some(value.into())
        })
    }

    #[test]
    fn follows_xdg() {
        let default = folders(&[("HOME", "/home/a"), ("XDG_CONFIG_HOME", "relative")]).unwrap();
        assert_eq!(
            default.config_file(),
            Path::new("/home/a/.config/recension/config.toml")
        );
        let custom = folders(&[("HOME", "/home/a"), ("XDG_CONFIG_HOME", "/c")]).unwrap();
        assert_eq!(custom.config_file(), Path::new("/c/recension/config.toml"));
        assert!(matches!(folders(&[]), Err(Error::NoHome)));
    }

    #[test]
    fn reads_the_library_folder() {
        let folders = folders(&[("HOME", "/home/a")]).unwrap();
        let file = Path::new("config.toml");
        let library = |text| Config::parse(text, file, &folders).map(|config| config.library);
        assert_eq!(library("library = '/music'").unwrap(), Path::new("/music"));
        assert_eq!(library("library = '~/m'").unwrap(), Path::new("/home/a/m"));
        assert!(matches!(
            library("library = 'm'"),
            Err(Error::RelativeLibrary(_))
        ));
        assert!(matches!(library(""), Err(Error::NoLibrary(_))));
        assert!(matches!(
            library("library = '/m'\nlibary = 1"),
            Err(Error::Invalid { .. })
        ));
    }

    #[test]
    fn every_choice_is_called_what_it_says() {
        let folders = folders(&[("HOME", "/home/a")]).unwrap();
        let parse = |setting: &str, name: &str| {
            let text = format!("library = '/m'\n{setting} = '{name}'");
            Config::parse(&text, Path::new("config.toml"), &folders).unwrap()
        };
        for page in FirstPage::ALL {
            assert_eq!(parse("first-page", page.name()).first_page, page);
        }
        for theme in Theme::ALL {
            assert_eq!(parse("theme", theme.name()).theme, theme);
        }
    }

    #[test]
    fn a_full_disk_keeps_the_old_file() {
        let folder = tempfile::TempDir::new().unwrap();
        let file = folder.path().join("config.toml");
        fs::write(&file, "old").unwrap();
        let error = replace(&file, |new| {
            new.write_all(b"ne")?;
            Err(io::ErrorKind::StorageFull.into())
        });
        assert_eq!(error.unwrap_err().kind(), io::ErrorKind::StorageFull);
        assert_eq!(fs::read_to_string(&file).unwrap(), "old");
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
    }
}
