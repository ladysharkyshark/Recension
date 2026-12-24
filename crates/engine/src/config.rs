//! Where things are.

use std::env;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// The settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// The folder with the music.
    pub library: PathBuf,
    /// The index file.
    pub index: PathBuf,
}

/// Why there are no usable settings.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The file doesn't exist.
    #[error(
        "there are no settings yet. Create {} with a line like this:\n\
         library = \"/path/to/your/music\"",
        .0.display()
    )]
    Missing(PathBuf),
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
        error: Box<toml::de::Error>,
    },
    /// The library isn't a full path.
    #[error("the library has to be a full path, but it's {}", .0.display())]
    RelativeLibrary(PathBuf),
    /// There's no home folder to look in.
    #[error("couldn't find your home folder, because HOME isn't set")]
    NoHome,
}

/// The settings file.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    library: PathBuf,
}

/// The user's folders, following the [XDG specification][xdg].
///
/// [xdg]: https://specifications.freedesktop.org/basedir-spec/latest/
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folders {
    home: PathBuf,
    config: PathBuf,
    data: PathBuf,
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

    fn from_vars(var: impl Fn(&str) -> Option<OsString>) -> Result<Self, Error> {
        // The specification says to ignore relative paths.
        let folder = |name| var(name).map(PathBuf::from).filter(|p| p.is_absolute());
        let home = folder("HOME").ok_or(Error::NoHome)?;
        Ok(Self {
            config: folder("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config")),
            data: folder("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share")),
            home,
        })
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
        let text = fs::read_to_string(file).map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => Error::Missing(file.to_owned()),
            _ => Error::Unreadable {
                path: file.to_owned(),
                error,
            },
        })?;
        Self::parse(&text, folders).map_err(|error| match error {
            ParseError::Toml(error) => Error::Invalid {
                path: file.to_owned(),
                error,
            },
            ParseError::Relative(library) => Error::RelativeLibrary(library),
        })
    }

    fn parse(text: &str, folders: &Folders) -> Result<Self, ParseError> {
        let File { library } = toml::from_str(text).map_err(|e| ParseError::Toml(Box::new(e)))?;
        let library = match library.strip_prefix("~") {
            Ok(rest) => folders.home.join(rest),
            Err(_) => library,
        };
        if !library.is_absolute() {
            return Err(ParseError::Relative(library));
        }
        Ok(Self {
            library,
            index: folders.data.join("recension/index.db"),
        })
    }
}

#[derive(Debug)]
enum ParseError {
    Toml(Box<toml::de::Error>),
    Relative(PathBuf),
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
        let library = |text| Config::parse(text, &folders).map(|config| config.library);
        assert_eq!(library("library = '/music'").unwrap(), Path::new("/music"));
        assert_eq!(library("library = '~/m'").unwrap(), Path::new("/home/a/m"));
        assert!(matches!(
            library("library = 'm'"),
            Err(ParseError::Relative(_))
        ));
        assert!(matches!(library(""), Err(ParseError::Toml(_))));
        assert!(matches!(
            library("library = '/m'\nlibary = 1"),
            Err(ParseError::Toml(_))
        ));
    }
}
